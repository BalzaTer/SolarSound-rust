//! Paroles des morceaux, cherchées dans cet ordre :
//! 1. un fichier `.lrc` à côté du morceau ;
//! 2. les paroles intégrées dans les tags ;
//! 3. le cache local ;
//! 4. la base en ligne LRCLIB (https://lrclib.net), gratuite et sans clé.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use lofty::file::TaggedFileExt;
use lofty::tag::ItemKey;
use serde::Deserialize;
use sha1::{Digest, Sha1};

const API: &str = "https://lrclib.net/api";
const USER_AGENT: &str = concat!("SolarSound/", env!("CARGO_PKG_VERSION"));
const TIMEOUT: Duration = Duration::from_secs(10);
/// Écart de durée toléré pour un résultat de la recherche large : au-delà,
/// c'est une autre version (live, radio…) et les temps seraient faux.
const DURATION_TOLERANCE: f64 = 3.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LyricLine {
    pub start: Duration,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Lyrics {
    /// Lignes horodatées, triées par temps.
    Synced(Vec<LyricLine>),
    /// Texte seul : affichable, mais sans défilement automatique.
    Plain(String),
    Instrumental,
}

/// Ce que l'on sait du morceau à chercher.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LyricsQuery {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration: Option<Duration>,
}

/// Champs utiles de la réponse JSON de LRCLIB (les autres sont ignorés).
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Record {
    duration: Option<f64>,
    instrumental: bool,
    plain_lyrics: Option<String>,
    synced_lyrics: Option<String>,
}

/// « 01:02.50 » → 62,5 s.
fn parse_time(tag: &str) -> Option<Duration> {
    let (minutes, seconds) = tag.split_once(':')?;
    let minutes: u32 = minutes.trim().parse().ok()?;
    let seconds: f64 = seconds.trim().parse().ok()?;
    if !(0.0..60.0).contains(&seconds) {
        return None;
    }
    Some(Duration::from_secs_f64(f64::from(minutes) * 60.0 + seconds))
}

/// Analyse le format LRC. Une ligne peut porter plusieurs temps
/// (`[00:10.00][01:20.00]Refrain`) ; les en-têtes (`[ar:…]`) sont ignorés.
pub fn parse_lrc(text: &str) -> Vec<LyricLine> {
    let mut lines = Vec::new();
    for raw in text.lines() {
        let mut rest = raw.trim_start_matches('\u{feff}').trim();
        let mut times = Vec::new();
        // On « épluche » les [temps] au début de la ligne, un par un.
        while let Some((tag, after)) = rest.strip_prefix('[').and_then(|r| r.split_once(']')) {
            let Some(time) = parse_time(tag) else { break };
            times.push(time);
            rest = after.trim_start();
        }
        for start in times {
            lines.push(LyricLine {
                start,
                text: rest.to_owned(),
            });
        }
    }
    lines.sort_by_key(|line| line.start);
    lines
}

/// Index de la ligne à mettre en évidence (`None` pendant l'introduction).
pub fn line_at(lines: &[LyricLine], position: Duration) -> Option<usize> {
    lines
        .partition_point(|line| line.start <= position)
        .checked_sub(1)
}

/// Texte brut ou LRC → `Lyrics`.
fn from_text(text: &str) -> Option<Lyrics> {
    let lines = parse_lrc(text);
    if !lines.is_empty() {
        Some(Lyrics::Synced(lines))
    } else if text.trim().is_empty() {
        None
    } else {
        Some(Lyrics::Plain(text.trim().to_owned()))
    }
}

fn from_record(record: &Record) -> Option<Lyrics> {
    if record.instrumental {
        return Some(Lyrics::Instrumental);
    }
    record
        .synced_lyrics
        .as_deref()
        .and_then(from_text)
        .or_else(|| record.plain_lyrics.as_deref().and_then(from_text))
}

/// Sans tag artiste, le titre vaut souvent « Artiste - Titre » (nom du fichier).
fn normalized(query: &LyricsQuery) -> LyricsQuery {
    let mut query = query.clone();
    if query.artist.trim().is_empty() {
        if let Some((artist, title)) = query.title.split_once(" - ") {
            (query.artist, query.title) = (artist.trim().to_owned(), title.trim().to_owned());
        }
    }
    query
}

fn embedded(track: &Path) -> Option<String> {
    let file = lofty::read_from_path(track).ok()?;
    let text = file
        .tags()
        .iter()
        .find_map(|tag| tag.get_string(&ItemKey::Lyrics))?;
    Some(text.to_owned())
}

fn cache_file(folder: &Path, query: &LyricsQuery) -> PathBuf {
    let seconds = query.duration.map_or(0, |duration| duration.as_secs());
    let key = format!(
        "{}\n{}\n{}\n{seconds}",
        query.artist, query.title, query.album
    )
    .to_lowercase();
    let name: String = Sha1::digest(key.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    folder.join(format!("{name}.lrc"))
}

/// Requête GET. `Ok(None)` = 404 (rien trouvé) ; `Err` = problème réseau.
fn http_get(url: &str, params: &[(&str, &str)]) -> io::Result<Option<String>> {
    let mut request = ureq::AgentBuilder::new()
        .timeout(TIMEOUT)
        .user_agent(USER_AGENT)
        .build()
        .get(url);
    for (key, value) in params {
        request = request.query(key, value);
    }
    match request.call() {
        Ok(response) => response.into_string().map(Some),
        Err(ureq::Error::Status(404, _)) => Ok(None),
        Err(error) => Err(io::Error::other(error.to_string())),
    }
}

/// Parmi les résultats de `/search`, garde la bonne durée, synchronisé d'abord.
fn best_match(records: Vec<Record>, duration: Option<Duration>) -> Option<Lyrics> {
    let mut candidates: Vec<Lyrics> = records
        .iter()
        .filter(|record| match (duration, record.duration) {
            (Some(wanted), Some(found)) => {
                (wanted.as_secs_f64() - found).abs() <= DURATION_TOLERANCE
            }
            _ => true,
        })
        .filter_map(from_record)
        .collect();
    // `false` se trie avant `true` : les paroles synchronisées passent devant.
    candidates.sort_by_key(|lyrics| !matches!(lyrics, Lyrics::Synced(_)));
    candidates.into_iter().next()
}

fn fetch_online(query: &LyricsQuery) -> io::Result<Option<Lyrics>> {
    let mut exact_plain = None;
    // 1. Correspondance exacte : l'API exige les quatre informations.
    if let Some(duration) = query.duration {
        if !query.artist.is_empty() && !query.album.is_empty() {
            let seconds = duration.as_secs_f64().round().to_string();
            let params = [
                ("track_name", query.title.as_str()),
                ("artist_name", query.artist.as_str()),
                ("album_name", query.album.as_str()),
                ("duration", seconds.as_str()),
            ];
            if let Some(body) = http_get(&format!("{API}/get"), &params)? {
                let record: Record = serde_json::from_str(&body)?;
                match from_record(&record) {
                    Some(Lyrics::Plain(text)) => exact_plain = Some(Lyrics::Plain(text)),
                    Some(lyrics) => return Ok(Some(lyrics)),
                    None => {}
                }
            }
        }
    }
    // 2. Recherche large : titre et artiste seulement.
    let mut params = vec![("track_name", query.title.as_str())];
    if !query.artist.is_empty() {
        params.push(("artist_name", query.artist.as_str()));
    }
    let found = match http_get(&format!("{API}/search"), &params)? {
        Some(body) => best_match(serde_json::from_str(&body)?, query.duration),
        None => None,
    };
    Ok(match found {
        Some(lyrics @ Lyrics::Synced(_)) => Some(lyrics),
        other => exact_plain.or(other),
    })
}

/// Ce que l'on écrit dans le cache : du LRC, du texte, ou un marqueur.
fn to_cache_text(lyrics: &Lyrics) -> String {
    match lyrics {
        Lyrics::Synced(lines) => lines
            .iter()
            .map(|line| {
                let millis = line.start.as_millis();
                format!(
                    "[{:02}:{:02}.{:03}]{}\n",
                    millis / 60_000,
                    millis / 1_000 % 60,
                    millis % 1_000,
                    line.text
                )
            })
            .collect(),
        Lyrics::Plain(text) => text.clone(),
        Lyrics::Instrumental => "[instrumental]".to_owned(),
    }
}

fn from_cache_text(text: &str) -> Option<Lyrics> {
    if text == "[instrumental]" {
        Some(Lyrics::Instrumental)
    } else {
        from_text(text)
    }
}

/// Point d'entrée, **bloquant** : à appeler depuis un thread séparé.
/// `track` vaut `None` pour une piste sans fichier (CD audio).
pub fn find_lyrics(
    track: Option<&Path>,
    cache_folder: Option<&Path>,
    query: &LyricsQuery,
) -> io::Result<Option<Lyrics>> {
    if let Some(track) = track {
        if let Ok(text) = fs::read_to_string(track.with_extension("lrc")) {
            if let Some(lyrics) = from_text(&text) {
                return Ok(Some(lyrics));
            }
        }
    }
    let tagged = track.and_then(embedded).and_then(|text| from_text(&text));
    if let Some(lyrics @ Lyrics::Synced(_)) = tagged {
        return Ok(Some(lyrics));
    }

    let query = normalized(query);
    let cached = cache_folder.map(|folder| cache_file(folder, &query));
    if let Some(text) = cached.as_ref().and_then(|file| fs::read_to_string(file).ok()) {
        if let Some(lyrics) = from_cache_text(&text) {
            return Ok(Some(lyrics));
        }
    }

    // Des paroles non synchronisées dans les tags servent de solution de repli.
    let online = match fetch_online(&query) {
        Ok(online) => online,
        Err(error) => return tagged.map(Some).ok_or(error),
    };
    if let (Some(lyrics), Some(file)) = (&online, &cached) {
        // Un cache impossible à écrire ne doit pas masquer les paroles.
        if let Some(folder) = file.parent() {
            let _ = fs::create_dir_all(folder).and_then(|()| fs::write(file, to_cache_text(lyrics)));
        }
    }
    Ok(match online {
        Some(lyrics @ Lyrics::Synced(_)) => Some(lyrics),
        other => tagged.or(other),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lrc_with_repeated_times_and_headers() {
        let lines = parse_lrc("[ar:Test]\n[00:10.50][01:00.00] bbb\n[00:02.00]aaa\n");
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].text, "aaa");
        assert_eq!(lines[2].start, Duration::from_secs(60));
        assert_eq!(line_at(&lines, Duration::from_secs(1)), None);
        assert_eq!(line_at(&lines, Duration::from_secs(11)), Some(1));
    }

    #[test]
    fn cache_text_round_trips() {
        let lyrics = Lyrics::Synced(parse_lrc("[01:02.345]aaa"));
        assert_eq!(from_cache_text(&to_cache_text(&lyrics)), Some(lyrics));
        assert_eq!(from_cache_text("[instrumental]"), Some(Lyrics::Instrumental));
    }

    #[test]
    fn search_prefers_synced_lyrics_of_the_right_duration() {
        let records: Vec<Record> = serde_json::from_str(
            r#"[{"duration":200,"plainLyrics":"plain"},
                {"duration":300,"syncedLyrics":"[00:01.00]live"},
                {"duration":201,"syncedLyrics":"[00:01.00]good","extra":1}]"#,
        )
        .unwrap();
        let found = best_match(records, Some(Duration::from_secs(200)));
        assert_eq!(found, Some(Lyrics::Synced(parse_lrc("[00:01.00]good"))));
    }

    #[test]
    fn splits_artist_from_file_name() {
        let query = normalized(&LyricsQuery {
            title: "Artiste - Titre".into(),
            artist: String::new(),
            album: String::new(),
            duration: None,
        });
        assert_eq!((query.artist.as_str(), query.title.as_str()), ("Artiste", "Titre"));
    }
}
