use std::collections::HashMap;
use std::fs;
use std::io::{self, Cursor};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::SystemTime;

use image::{ImageReader, Limits};
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::tag::{Accessor, ItemKey};

const SIDECAR_IMAGE_EXTENSIONS: [&str; 6] = ["jpg", "jpeg", "png", "bmp", "gif", "webp"];
const COVER_NAME_HINTS: [&str; 5] = ["cover", "folder", "front", "album", "art"];
const MAX_COVER_DIMENSION: u32 = 8_192;
const MAX_COVER_ALLOCATION: u64 = 128 * 1024 * 1024;
const COVER_THUMBNAIL_SIZE: u32 = 96;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioMetadata {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub genre: Option<String>,
    pub duration_seconds: f64,
    pub bpm: Option<f64>,
    pub cover_art: Option<Vec<u8>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CoverArtThumbnail {
    pub size: [usize; 2],
    pub rgba: Vec<u8>,
}

pub fn decode_cover_art_thumbnail(bytes: &[u8]) -> io::Result<CoverArtThumbnail> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_COVER_DIMENSION);
    limits.max_image_height = Some(MAX_COVER_DIMENSION);
    limits.max_alloc = Some(MAX_COVER_ALLOCATION);
    reader.limits(limits);
    let image = reader
        .decode()
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    if image.width() > MAX_COVER_DIMENSION || image.height() > MAX_COVER_DIMENSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "les dimensions de la pochette dépassent la limite autorisée",
        ));
    }

    let thumbnail =
        if image.width() <= COVER_THUMBNAIL_SIZE && image.height() <= COVER_THUMBNAIL_SIZE {
            image.to_rgba8()
        } else {
            image
                .thumbnail(COVER_THUMBNAIL_SIZE, COVER_THUMBNAIL_SIZE)
                .to_rgba8()
        };
    Ok(CoverArtThumbnail {
        size: [thumbnail.width() as usize, thumbnail.height() as usize],
        rgba: thumbnail.into_raw(),
    })
}

pub fn read_audio_metadata(path: &Path) -> io::Result<AudioMetadata> {
    let tagged_file = lofty::read_from_path(path)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let tags = tagged_file.tags();

    let title = tags
        .iter()
        .filter_map(|tag| tag.title())
        .map(|value| value.trim().to_owned())
        .find(|value| !value.is_empty())
        .unwrap_or_else(|| {
            path.file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        });
    let artist = first_tag_text(tags.iter().filter_map(|tag| tag.artist()));
    let album = first_tag_text(tags.iter().filter_map(|tag| tag.album()));
    let genre = first_tag_text(tags.iter().filter_map(|tag| tag.genre()));
    let genre = (!genre.is_empty()).then_some(genre);
    let bpm = tags.iter().find_map(|tag| {
        tag.get_string(&ItemKey::Bpm)
            .and_then(parse_bpm)
            .or_else(|| tag.get_string(&ItemKey::IntegerBpm).and_then(parse_bpm))
    });
    let duration_seconds = tagged_file.properties().duration().as_secs_f64();
    let embedded_cover = tags
        .iter()
        .flat_map(|tag| tag.pictures())
        .find(|picture| !picture.data().is_empty())
        .map(|picture| picture.data().to_vec());
    let cover_art = match embedded_cover {
        Some(cover_art) => Some(cover_art),
        None => read_sidecar_cover_art(path)?,
    };

    Ok(AudioMetadata {
        title,
        artist,
        album,
        genre,
        duration_seconds,
        bpm,
        cover_art,
    })
}

fn first_tag_text<'a>(values: impl Iterator<Item = std::borrow::Cow<'a, str>>) -> String {
    values
        .map(|value| value.trim().to_owned())
        .find(|value| !value.is_empty())
        .unwrap_or_default()
}

fn parse_bpm(value: &str) -> Option<f64> {
    let bpm = value.trim().parse::<f64>().ok()?;
    (bpm.is_finite() && bpm > 0.0).then_some(bpm)
}

/// Images d'un dossier : (nom en minuscules, chemin).
type Images = Arc<Vec<(String, PathBuf)>>;

/// Liste les images d'un dossier une seule fois tant qu'il ne change pas : sans
/// cela, un dossier de 1 000 pistes serait parcouru 1 000 fois.
fn folder_images(directory: &Path) -> io::Result<Images> {
    static CACHE: LazyLock<Mutex<HashMap<PathBuf, (SystemTime, Images)>>> =
        LazyLock::new(Mutex::default);
    let modified = fs::metadata(directory)?.modified().ok();
    let cache = || CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((since, images)) = cache().get(directory) {
        if Some(*since) == modified {
            return Ok(Arc::clone(images));
        }
    }

    let mut images = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        let extension = path
            .extension()
            .and_then(|extension| extension.to_str())
            .map(str::to_ascii_lowercase);
        if !extension
            .as_deref()
            .is_some_and(|extension| SIDECAR_IMAGE_EXTENSIONS.contains(&extension))
            || !path.is_file()
        {
            continue;
        }
        let filename = entry.file_name().to_string_lossy().to_lowercase();
        images.push((filename, path));
    }
    let images = Arc::new(images);
    if let Some(modified) = modified {
        cache().insert(directory.to_path_buf(), (modified, Arc::clone(&images)));
    }
    Ok(images)
}

fn read_sidecar_cover_art(audio_path: &Path) -> io::Result<Option<Vec<u8>>> {
    let directory = audio_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let base_name = audio_path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    let mut candidates = Vec::new();

    for (filename, path) in folder_images(directory)?.iter() {
        let preferred_name = COVER_NAME_HINTS.iter().any(|hint| filename.contains(hint));
        if preferred_name || (!base_name.is_empty() && filename.contains(&base_name)) {
            candidates.push((preferred_name, filename.clone(), path.clone()));
        }
    }

    candidates.sort_by_key(|(preferred, filename, _)| (!preferred, filename.clone()));
    for (_, _, candidate) in candidates {
        let bytes = fs::read(candidate)?;
        if !bytes.is_empty() {
            return Ok(Some(bytes));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::{decode_cover_art_thumbnail, parse_bpm, read_audio_metadata};
    use lofty::config::WriteOptions;
    use lofty::picture::{MimeType, Picture, PictureType};
    use lofty::tag::{Accessor, ItemKey, Tag, TagExt, TagType};
    use std::fs;
    use std::io::Cursor;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temporary_folder() -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let folder = std::env::temp_dir().join(format!("solarsound-metadata-test-{unique}"));
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn write_pcm_wave(path: &PathBuf, sample_rate: u32) {
        let samples = vec![0_i16; sample_rate as usize];
        let data_len = (samples.len() * 2) as u32;
        let mut wav = Vec::with_capacity(44 + data_len as usize);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_len).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16_u32.to_le_bytes());
        wav.extend_from_slice(&1_u16.to_le_bytes());
        wav.extend_from_slice(&1_u16.to_le_bytes());
        wav.extend_from_slice(&sample_rate.to_le_bytes());
        wav.extend_from_slice(&(sample_rate * 2).to_le_bytes());
        wav.extend_from_slice(&2_u16.to_le_bytes());
        wav.extend_from_slice(&16_u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_len.to_le_bytes());
        for sample in samples {
            wav.extend_from_slice(&sample.to_le_bytes());
        }
        fs::write(path, wav).unwrap();
    }

    #[test]
    fn reads_filename_duration_and_sidecar_cover_fallbacks() {
        let folder = temporary_folder();
        let path = folder.join("untagged.wav");
        write_pcm_wave(&path, 8_000);
        fs::write(folder.join("front-cover.jpg"), b"cover bytes").unwrap();

        let metadata = read_audio_metadata(&path).unwrap();

        assert_eq!(metadata.title, "untagged");
        assert!(metadata.artist.is_empty());
        assert!(metadata.album.is_empty());
        assert_eq!(metadata.duration_seconds, 1.0);
        assert_eq!(metadata.bpm, None);
        assert_eq!(metadata.cover_art.as_deref(), Some(&b"cover bytes"[..]));
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn extracts_tag_values_and_ignores_invalid_bpm_values() {
        let folder = temporary_folder();
        let path = folder.join("tagged.wav");
        write_pcm_wave(&path, 8_000);
        let mut tag = Tag::new(TagType::Id3v2);
        tag.set_title("  Tagged title  ".to_owned());
        tag.set_artist("Artist".to_owned());
        tag.set_album("Album".to_owned());
        tag.set_genre("Ambient".to_owned());
        tag.insert_text(ItemKey::IntegerBpm, "128".to_owned());
        tag.push_picture(Picture::new_unchecked(
            PictureType::CoverFront,
            Some(MimeType::Png),
            None,
            b"embedded cover".to_vec(),
        ));
        fs::write(folder.join("front-cover.jpg"), b"sidecar cover").unwrap();
        tag.save_to_path(&path, WriteOptions::default()).unwrap();

        let metadata = read_audio_metadata(&path).unwrap();

        assert_eq!(metadata.title, "Tagged title");
        assert_eq!(metadata.artist, "Artist");
        assert_eq!(metadata.album, "Album");
        assert_eq!(metadata.genre.as_deref(), Some("Ambient"));
        assert_eq!(metadata.bpm, Some(128.0));
        assert_eq!(metadata.cover_art.as_deref(), Some(&b"embedded cover"[..]));
        assert_eq!(parse_bpm("128.5"), Some(128.5));
        assert_eq!(parse_bpm("NaN"), None);
        assert_eq!(parse_bpm("0"), None);
        assert_eq!(parse_bpm("not a bpm"), None);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn reports_invalid_audio_instead_of_returning_success_shaped_defaults() {
        let folder = temporary_folder();
        let path = folder.join("broken.wav");
        fs::write(&path, b"not a wave").unwrap();

        assert!(read_audio_metadata(&path).is_err());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn decodes_cover_art_to_a_bounded_rgba_thumbnail() {
        let image = image::RgbaImage::from_pixel(200, 100, image::Rgba([12, 34, 56, 255]));
        let mut encoded = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut encoded, image::ImageFormat::Png)
            .unwrap();

        let thumbnail = decode_cover_art_thumbnail(encoded.get_ref()).unwrap();

        assert_eq!(thumbnail.size, [96, 48]);
        assert_eq!(thumbnail.rgba.len(), 96 * 48 * 4);
        assert_eq!(&thumbnail.rgba[..4], &[12, 34, 56, 255]);
    }

    #[test]
    fn rejects_invalid_cover_art_bytes() {
        assert!(decode_cover_art_thumbnail(b"not an image").is_err());
    }

    #[test]
    fn rejects_cover_art_that_exceeds_the_input_dimension_limit() {
        let image = image::RgbaImage::new(8_193, 1);
        let mut encoded = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut encoded, image::ImageFormat::Png)
            .unwrap();

        assert_eq!(
            decode_cover_art_thumbnail(encoded.get_ref())
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::InvalidData
        );
    }
}
