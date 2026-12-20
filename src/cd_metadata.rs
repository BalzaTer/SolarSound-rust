//! Métadonnées d'un CD audio (titres, artiste, album, pochette) retrouvées à
//! partir du sommaire du disque (TOC). Port de `audio/cd_metadata.py`.
//!
//! Sources, dans l'ordre (comme EAC / CUETools) :
//! 1. **Disc ID MusicBrainz exact** (SHA-1 du TOC) : le disque est connu ou non ;
//! 2. **CUETools DB**, très fournie sur les disques que MusicBrainz ignore ;
//! 3. **Recherche floue MusicBrainz** (`?toc=…`), gardée seulement si les
//!    durées des pistes correspondent à celles du disque.

use std::io::Read;
use std::time::Duration;

use serde_json::Value;
use sha1::{Digest, Sha1};

use crate::cd::CdToc;

const MB_DISCID_URL: &str = "https://musicbrainz.org/ws/2/discid/";
const COVER_ART_URL: &str = "https://coverartarchive.org/release/";
const CTDB_URL: &str = "http://db.cuetools.net/lookup2.php";
/// MusicBrainz exige un User-Agent identifiant l'application.
const USER_AGENT: &str = "SolarSound-MusicPlayer/1.0 ( https://github.com/BalzaTer/SolarSound )";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_RESPONSE_BYTES: u64 = 10 * 1024 * 1024;
/// Écart lead-out/lead-in + pré-gap entre la session audio et une session de
/// données sur un CD « enhanced ».
const DATA_SESSION_GAP: i64 = 11_400;
const DATA_TRACK_FLAG: u8 = 0x04;

/// Disque identifié.
#[derive(Clone, Debug, PartialEq)]
pub struct CdRelease {
    /// Identifiant de la release MusicBrainz (pour la pochette).
    pub mbid: Option<String>,
    pub album: String,
    pub artist: String,
    pub year: String,
    /// Titre de chaque piste audio, dans l'ordre du disque.
    pub tracks: Vec<String>,
    pub track_lengths_ms: Vec<Option<i64>>,
    pub source: &'static str,
    pub exact: bool,
}

// ───────────────────────── Analyse du TOC ─────────────────────────

/// Partie **audio uniquement** d'un TOC, telle qu'attendue par MusicBrainz.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioToc {
    pub first: i64,
    pub last: i64,
    pub leadout: i64,
    pub offsets: Vec<i64>,
}

/// Les CD « enhanced » ont une piste de données en dernier : elle ne doit pas
/// entrer dans l'identifiant, et le lead-out devient son début moins 11 400.
pub fn audio_toc(toc: &CdToc) -> Option<AudioToc> {
    let offsets = &toc.track_offsets;
    if offsets.is_empty() {
        return None;
    }
    // Sans information de contrôle, on suppose que tout est audio.
    let no_controls = vec![0u8; offsets.len()];
    let controls = if toc.track_controls.len() == offsets.len() {
        &toc.track_controls
    } else {
        &no_controls
    };
    let is_data = |index: usize| controls[index] & DATA_TRACK_FLAG != 0;
    // Une piste de données en tête casse la numérotation : on n'affirme rien.
    if is_data(0) {
        return None;
    }
    let audio_count = (0..offsets.len())
        .find(|&index| is_data(index))
        .unwrap_or(offsets.len());
    let mut leadout = toc.leadout_offset;
    if audio_count < offsets.len() {
        leadout = offsets[audio_count] - DATA_SESSION_GAP;
    }
    let audio_offsets = offsets[..audio_count].to_vec();
    let first = i64::from(toc.first_track);
    let last = first + audio_count as i64 - 1;
    if leadout <= *audio_offsets.last()? {
        return None; // TOC incohérent
    }
    Some(AudioToc {
        first,
        last,
        leadout,
        offsets: audio_offsets,
    })
}

/// Base64 standard (avec `=`), suffisant pour les 20 octets d'un SHA-1.
fn base64_standard(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let value = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for index in 0..4 {
            if index <= chunk.len() {
                out.push(ALPHABET[((value >> (18 - 6 * index)) & 0x3F) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Disc ID MusicBrainz (28 caractères) : SHA-1 de la chaîne ASCII « premier
/// dernier » (`%02X`) puis 100 offsets sur 8 chiffres hexadécimaux (0 =
/// lead-out, 1..99 = pistes), en base64 avec `+ / =` remplacés par `. _ -`.
pub fn compute_disc_id(toc: &CdToc) -> Option<String> {
    let parsed = audio_toc(toc)?;
    let mut entries = [0_i64; 100];
    entries[0] = parsed.leadout;
    for (index, offset) in parsed.offsets.iter().enumerate() {
        let number = parsed.first + index as i64;
        if (1..=99).contains(&number) {
            entries[number as usize] = *offset;
        }
    }
    let mut payload = format!("{:02X}{:02X}", parsed.first, parsed.last);
    for entry in entries {
        payload.push_str(&format!("{entry:08X}"));
    }
    let digest = Sha1::digest(payload.as_bytes());
    Some(
        base64_standard(&digest)
            .replace('+', ".")
            .replace('/', "_")
            .replace('=', "-"),
    )
}

/// Identifiant FreeDB/CDDB (8 chiffres hexadécimaux).
pub fn compute_freedb_id(toc: &CdToc) -> Option<String> {
    let parsed = audio_toc(toc)?;
    let digit_sum = |mut value: i64| {
        let mut total = 0;
        while value > 0 {
            total += value % 10;
            value /= 10;
        }
        total
    };
    let checksum: i64 = parsed
        .offsets
        .iter()
        .map(|offset| digit_sum(offset / 75))
        .sum();
    let total_seconds = parsed.leadout / 75 - parsed.offsets[0] / 75;
    let id = ((checksum % 255) << 24) | (total_seconds << 8) | parsed.offsets.len() as i64;
    Some(format!("{:08x}", id & 0xFFFF_FFFF))
}

/// Paramètre TOC textuel de la recherche floue et de CUETools :
/// « premier dernier leadout off1 off2 … ».
pub fn build_toc_string(toc: &CdToc) -> Option<String> {
    let parsed = audio_toc(toc)?;
    let mut values = vec![parsed.first, parsed.last, parsed.leadout];
    values.extend(parsed.offsets);
    Some(
        values
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(" "),
    )
}

/// Durée de chaque piste audio en millisecondes, déduite du TOC : la signature
/// la plus discriminante d'un disque.
pub fn toc_track_lengths_ms(toc: &CdToc) -> Option<Vec<i64>> {
    let parsed = audio_toc(toc)?;
    let mut bounds = parsed.offsets.clone();
    bounds.push(parsed.leadout);
    Some(
        bounds
            .windows(2)
            .map(|pair| (pair[1] - pair[0]) * 1000 / 75)
            .collect(),
    )
}

/// Les durées d'une release correspondent-elles à celles du disque ? Tolérance
/// large (4 s) ; une piste sans durée connue n'invalide pas, mais il faut une
/// majorité de durées renseignées pour conclure.
fn lengths_match(toc_lengths: &[i64], release_lengths: &[Option<i64>]) -> bool {
    const TOLERANCE_MS: i64 = 4000;
    if toc_lengths.is_empty() || toc_lengths.len() != release_lengths.len() {
        return false;
    }
    let known: Vec<(i64, i64)> = toc_lengths
        .iter()
        .zip(release_lengths)
        .filter_map(|(a, b)| b.filter(|b| *b != 0).map(|b| (*a, b)))
        .collect();
    if known.len() < (toc_lengths.len() / 2).max(1) {
        return false;
    }
    known.iter().all(|(a, b)| (a - b).abs() <= TOLERANCE_MS)
}

// ───────────────────────── Réponses des services ─────────────────────────

/// Convertit une release de l'API MusicBrainz au format interne.
fn parse_release(release: &Value, disc_id: Option<&str>, expected_tracks: usize) -> CdRelease {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let album = text(&release["title"]);
    let credit = &release["artist-credit"][0];
    let artist = credit["name"]
        .as_str()
        .or_else(|| credit["artist"]["name"].as_str())
        .unwrap_or_default()
        .to_owned();
    let year: String = text(&release["date"]).chars().take(4).collect();

    // Une release peut contenir plusieurs disques (coffret) : choisir le bon.
    let media = release["media"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let by_disc_id = disc_id.and_then(|id| {
        media.iter().find(|medium| {
            medium["discs"]
                .as_array()
                .is_some_and(|discs| discs.iter().any(|disc| disc["id"] == id))
        })
    });
    let chosen = by_disc_id
        .or_else(|| {
            media
                .iter()
                .find(|medium| medium["track-count"].as_u64() == Some(expected_tracks as u64))
        })
        .or_else(|| media.first());

    let mut tracks = Vec::new();
    let mut track_lengths_ms = Vec::new();
    if let Some(medium) = chosen {
        for track in medium["tracks"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(&[])
        {
            let recording = &track["recording"];
            let title = track["title"]
                .as_str()
                .or_else(|| recording["title"].as_str())
                .unwrap_or_default();
            tracks.push(title.to_owned());
            let length = track["length"]
                .as_i64()
                .or_else(|| recording["length"].as_i64());
            track_lengths_ms.push(length.filter(|length| *length != 0));
        }
    }
    CdRelease {
        mbid: release["id"].as_str().map(str::to_owned),
        album,
        artist,
        year,
        tracks,
        track_lengths_ms,
        source: "musicbrainz",
        exact: disc_id.is_some(),
    }
}

/// Note une release candidate pour ne pas retomber sur `releases[0]`.
fn score_release(release: &CdRelease, expected_tracks: usize) -> i32 {
    let mut score = 0;
    if release.tracks.len() == expected_tracks {
        score += 100;
    }
    if !release.tracks.is_empty() && release.tracks.iter().all(|title| !title.is_empty()) {
        score += 20; // aucun titre vide
    }
    if !release.artist.is_empty() {
        score += 10;
    }
    if !release.year.is_empty() {
        score += 5;
    }
    if !release.album.is_empty() {
        score += 5;
    }
    score
}

/// Releases d'une réponse JSON MusicBrainz, déjà converties.
fn releases_from_json(raw: &[u8], disc_id: Option<&str>, expected: usize) -> Vec<CdRelease> {
    let Ok(data) = serde_json::from_slice::<Value>(raw) else {
        return Vec::new();
    };
    data["releases"]
        .as_array()
        .map(|releases| {
            releases
                .iter()
                .map(|release| parse_release(release, disc_id, expected))
                .collect()
        })
        .unwrap_or_default()
}

/// Réponse XML de CUETools DB (`<metadata album= artist= year=><track name=/>…`).
fn parse_ctdb(raw: &[u8]) -> Option<CdRelease> {
    let text = std::str::from_utf8(raw).ok()?;
    let document = roxmltree::Document::parse(text).ok()?;
    let entry = document
        .descendants()
        .find(|node| node.is_element() && node.tag_name().name() == "metadata")?;
    let attribute = |name: &str| entry.attribute(name).unwrap_or_default().to_owned();
    let tracks: Vec<String> = entry
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "track")
        .map(|node| node.attribute("name").unwrap_or_default().to_owned())
        .collect();
    let album = attribute("album");
    if album.is_empty() && tracks.is_empty() {
        return None;
    }
    Some(CdRelease {
        mbid: None, // pas de pochette Cover Art Archive dans ce cas
        album,
        artist: attribute("artist"),
        year: attribute("year").chars().take(4).collect(),
        track_lengths_ms: vec![None; tracks.len()],
        tracks,
        source: "ctdb",
        exact: true,
    })
}

// ───────────────────────── Requêtes HTTP ─────────────────────────

fn http_get(url: &str, query: &[(&str, &str)]) -> Option<Vec<u8>> {
    let agent = ureq::AgentBuilder::new()
        .timeout(REQUEST_TIMEOUT)
        .user_agent(USER_AGENT)
        .build();
    let mut request = agent.get(url).set(
        "Accept",
        "application/json, application/xml;q=0.9, */*;q=0.5",
    );
    for (key, value) in query {
        request = request.query(key, value);
    }
    let response = request.call().ok()?;
    let mut body = Vec::new();
    response
        .into_reader()
        .take(MAX_RESPONSE_BYTES)
        .read_to_end(&mut body)
        .ok()?;
    Some(body)
}

/// Correspondance **exacte** par Disc ID MusicBrainz.
fn fetch_release_by_discid(toc: &CdToc) -> Option<CdRelease> {
    let disc_id = compute_disc_id(toc)?;
    let expected = audio_toc(toc)?.offsets.len();
    let raw = http_get(
        &format!("{MB_DISCID_URL}{disc_id}"),
        &[
            ("fmt", "json"),
            ("inc", "recordings+artist-credits+discids"),
            ("cdstubs", "no"),
        ],
    )?;
    // Plusieurs éditions peuvent partager le disc ID : la liste de pistes la
    // plus complète gagne.
    releases_from_json(&raw, Some(&disc_id), expected)
        .into_iter()
        .max_by_key(|release| score_release(release, expected))
}

/// Recherche floue MusicBrainz par TOC (dernier recours).
fn fetch_release_fuzzy(toc: &CdToc) -> Option<CdRelease> {
    let toc_string = build_toc_string(toc)?;
    let expected = audio_toc(toc)?.offsets.len();
    let toc_lengths = toc_track_lengths_ms(toc)?;
    let raw = http_get(
        &format!("{MB_DISCID_URL}-"),
        &[
            ("toc", &toc_string),
            ("fmt", "json"),
            ("inc", "recordings+artist-credits"),
            ("cdstubs", "no"),
        ],
    )?;
    // En recherche floue, MusicBrainz renvoie volontiers des disques sans
    // rapport qui ont le même nombre de pistes : seules les durées les écartent.
    let mut best = releases_from_json(&raw, None, expected)
        .into_iter()
        .filter(|release| lengths_match(&toc_lengths, &release.track_lengths_ms))
        .max_by_key(|release| score_release(release, expected))?;
    best.exact = false;
    Some(best)
}

/// Base CUETools (CTDB), qui couvre beaucoup de disques absents de MusicBrainz.
fn fetch_release_from_ctdb(toc: &CdToc) -> Option<CdRelease> {
    let toc_string = build_toc_string(toc)?.replace(' ', ":");
    let raw = http_get(
        CTDB_URL,
        &[
            ("version", "3"),
            ("ctdb", "1"),
            ("metadata", "extensive"),
            ("fuzzy", "0"),
            ("toc", &toc_string),
        ],
    )?;
    parse_ctdb(&raw)
}

/// Point d'entrée : essaie les sources dans l'ordre exact → CUETools → flou.
/// Bloquant (réseau) : à appeler depuis un thread.
pub fn fetch_release_by_toc(toc: &CdToc) -> Option<CdRelease> {
    fetch_release_by_discid(toc)
        .or_else(|| fetch_release_from_ctdb(toc))
        .or_else(|| fetch_release_fuzzy(toc))
}

/// Pochette de la release via Cover Art Archive (`None` si absente : cas normal).
pub fn fetch_cover_art(mbid: &str) -> Option<Vec<u8>> {
    http_get(&format!("{COVER_ART_URL}{mbid}/front-500"), &[]).filter(|bytes| !bytes.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toc(offsets: &[i64], controls: &[u8], leadout: i64) -> CdToc {
        CdToc {
            first_track: 1,
            track_offsets: offsets.to_vec(),
            track_controls: controls.to_vec(),
            leadout_offset: leadout,
        }
    }

    // Valeurs de référence calculées avec la version Python (`cd_metadata.py`).
    #[test]
    fn disc_ids_match_the_python_implementation() {
        let audio = toc(&[150, 18000, 40000, 61000], &[0, 0, 0, 0], 85000);
        assert_eq!(
            compute_disc_id(&audio).as_deref(),
            Some("g1BtWldc4itSllBQ6esIfR6JkQI-")
        );
        assert_eq!(compute_freedb_id(&audio).as_deref(), Some("1f046b04"));
        assert_eq!(
            build_toc_string(&audio).as_deref(),
            Some("1 4 85000 150 18000 40000 61000")
        );
        assert_eq!(
            toc_track_lengths_ms(&audio),
            Some(vec![238_000, 293_333, 280_000, 320_000])
        );
    }

    #[test]
    fn enhanced_cd_ignores_the_trailing_data_track() {
        let enhanced = toc(&[150, 18000, 40000, 61000, 90000], &[0, 0, 0, 0, 4], 120000);
        assert_eq!(
            compute_disc_id(&enhanced).as_deref(),
            Some("8V9vChqiEvqGNHIg1j9_oEeH08o-")
        );
        assert_eq!(compute_freedb_id(&enhanced).as_deref(), Some("1f041604"));
        let parsed = audio_toc(&enhanced).expect("toc audio");
        assert_eq!((parsed.first, parsed.last, parsed.leadout), (1, 4, 78_600));
        // Piste de données en tête ou TOC incohérent : on n'affirme rien.
        assert!(audio_toc(&toc(&[150, 18000], &[4, 0], 40000)).is_none());
        assert!(audio_toc(&toc(&[150, 18000], &[0, 0], 18000)).is_none());
        assert!(audio_toc(&toc(&[], &[], 100)).is_none());
    }

    fn musicbrainz_json() -> Vec<u8> {
        br#"{"releases":[
          {"id":"incomplete","title":"Album","date":"1999-05-01","artist-credit":[{"name":"Artiste"}],
           "media":[{"track-count":4,"discs":[{"id":"g1BtWldc4itSllBQ6esIfR6JkQI-"}],
             "tracks":[{"title":"A","length":238000},{"title":"","length":293333},{"title":"C","length":280000},{"title":"D","length":320000}]}]},
          {"id":"complete","title":"Album (deluxe)","date":"1999","artist-credit":[{"artist":{"name":"Artiste"}}],
           "media":[{"track-count":9,"discs":[],"tracks":[]},
                    {"track-count":4,"discs":[{"id":"g1BtWldc4itSllBQ6esIfR6JkQI-"}],
             "tracks":[{"title":"A","length":238000},{"recording":{"title":"B","length":293333}},{"title":"C","length":280000},{"title":"D","length":320000}]}]}
        ]}"#
        .to_vec()
    }

    #[test]
    fn parses_musicbrainz_and_prefers_the_most_complete_release() {
        let raw = musicbrainz_json();
        let releases = releases_from_json(&raw, Some("g1BtWldc4itSllBQ6esIfR6JkQI-"), 4);
        assert_eq!(releases.len(), 2);
        let best = releases
            .into_iter()
            .max_by_key(|release| score_release(release, 4))
            .expect("release");
        assert_eq!(best.mbid.as_deref(), Some("complete"));
        assert_eq!(best.artist, "Artiste");
        assert_eq!(best.year, "1999");
        // Le bon médium est choisi par disc ID, titre/durée repris de la recording.
        assert_eq!(best.tracks, ["A", "B", "C", "D"]);
        assert_eq!(best.track_lengths_ms[1], Some(293_333));
        assert!(best.exact);
        assert!(releases_from_json(b"pas du json", None, 4).is_empty());
    }

    #[test]
    fn fuzzy_results_must_match_the_disc_durations() {
        let toc_lengths = [238_000, 293_333, 280_000, 320_000];
        let near = [Some(239_000), Some(292_000), None, Some(321_000)];
        let far = [Some(100_000), Some(293_333), Some(280_000), Some(320_000)];
        assert!(lengths_match(&toc_lengths, &near));
        assert!(!lengths_match(&toc_lengths, &far));
        // Trop peu de durées connues pour conclure, ou nombre de pistes différent.
        assert!(!lengths_match(
            &toc_lengths,
            &[None, None, None, Some(320_000)]
        ));
        assert!(!lengths_match(&toc_lengths, &near[..3]));
    }

    #[test]
    fn parses_cuetools_xml_with_or_without_namespace() {
        let xml = br#"<?xml version="1.0"?>
          <ctdb xmlns="http://db.cuetools.net/ns/mmd-1.0#"><entry>
            <metadata source="musicbrainz" album="Mon album" artist="Moi" year="2003-01-01">
              <track name="Un"/><track name="Deux"/>
            </metadata></entry></ctdb>"#;
        let release = parse_ctdb(xml).expect("release");
        assert_eq!(release.album, "Mon album");
        assert_eq!(release.year, "2003");
        assert_eq!(release.tracks, ["Un", "Deux"]);
        assert_eq!(release.source, "ctdb");
        assert!(parse_ctdb(b"<ctdb><entry><metadata/></entry></ctdb>").is_none());
        assert!(parse_ctdb(b"pas du xml").is_none());
    }
}
