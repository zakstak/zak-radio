use anyhow::{Result, ensure};
use serde::Deserialize;

#[derive(Default)]
pub(super) struct Display {
    pub display_text: String,
    pub status: String,
    pub synced: bool,
}

#[derive(Deserialize)]
struct Lyrics {
    version: u8,
    track_id: String,
    audio_sha256: String,
    duration: f64,
    #[serde(default, deserialize_with = "super::nullable")]
    display_text: String,
    #[serde(default, deserialize_with = "super::nullable")]
    source_lyrics_sha256: String,
    #[serde(default)]
    origin: String,
    #[serde(default, deserialize_with = "super::nullable")]
    cues: Vec<Cue>,
    quality: Quality,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Quality {
    status: String,
    candidate_lines: usize,
    aligned_lines: usize,
    line_coverage: f64,
    word_coverage: f64,
    timing_coverage: f64,
    mean_confidence: f64,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Cue {
    start: f64,
    end: f64,
    text: String,
    #[serde(deserialize_with = "super::nullable")]
    secondary_text: String,
    #[serde(deserialize_with = "super::nullable")]
    section: String,
    #[serde(deserialize_with = "super::nullable")]
    quality_status: String,
    #[serde(deserialize_with = "super::nullable")]
    origin: String,
    #[serde(deserialize_with = "super::nullable")]
    secondary_origin: String,
    #[serde(deserialize_with = "super::nullable")]
    vocal_evidence: String,
    timing_consensus: i64,
    line_coverage: f64,
    mean_confidence: f64,
    #[serde(deserialize_with = "super::nullable")]
    words: Vec<Word>,
    #[serde(deserialize_with = "super::nullable")]
    secondary_words: Vec<Word>,
}

#[derive(Deserialize)]
struct Word {
    text: String,
    start: f64,
    end: f64,
    #[serde(default)]
    confidence: f64,
}

fn unit(value: f64) -> bool {
    (0.0..=1.0).contains(&value)
}

pub(super) fn parse(data: &[u8], id: &str, sha: &str, duration: f64) -> Result<Display> {
    let lyrics: Lyrics = serde_json::from_slice(data)?;
    let q = lyrics.quality;
    let count = lyrics.cues.len();
    ensure!(
        lyrics.track_id == id
            && lyrics.audio_sha256 == sha
            && (lyrics.duration - duration).abs() <= 0.5,
        "timed lyrics mismatch"
    );
    ensure!(
        count <= 5000 && matches!(lyrics.version, 1 | 2) && (lyrics.version == 2 || count > 0),
        "invalid timing version or cue count"
    );
    if lyrics.version == 2 {
        ensure!(
            (1..=1 << 20).contains(&lyrics.display_text.len())
                && matches!(
                    lyrics.origin.as_str(),
                    "provided" | "reconciled" | "transcribed"
                )
                && (q.status == "warning" || (q.status == "verified" && count > 0))
                && (lyrics.source_lyrics_sha256.is_empty()
                    || super::fingerprint(&lyrics.source_lyrics_sha256))
                && unit(q.timing_coverage),
            "invalid display lyrics"
        );
    }
    ensure!(
        q.candidate_lines >= count
            && q.aligned_lines == count
            && [q.line_coverage, q.word_coverage, q.mean_confidence]
                .into_iter()
                .all(unit),
        "invalid timing quality"
    );
    let mut previous = 0.0;
    for cue in lyrics.cues {
        ensure!(
            (1..=4096).contains(&cue.text.len())
                && cue.secondary_text.len() <= 4096
                && cue.section.len() <= 160
                && (lyrics.version == 1 || cue.section.is_empty())
                && matches!(cue.quality_status.as_str(), "" | "verified" | "warning")
                && matches!(
                    cue.origin.as_str(),
                    "" | "source" | "recovered-source" | "transcribed" | "transcribed-missing"
                )
                && matches!(cue.secondary_origin.as_str(), "" | "transcribed-missing")
                && matches!(cue.vocal_evidence.as_str(), "" | "selected" | "backing")
                && unit(cue.mean_confidence)
                && unit(cue.line_coverage)
                && cue.timing_consensus >= 0,
            "invalid timed cue"
        );
        ensure!(
            cue.start >= previous && cue.end > cue.start && cue.end <= duration + 0.25,
            "invalid cue time"
        );
        previous = cue.start;
        for (primary, words) in [(true, cue.words), (false, cue.secondary_words)] {
            ensure!(words.len() <= 500, "too many timed words");
            let mut last = cue.start;
            for w in words {
                ensure!(
                    (1..=4096).contains(&w.text.len()) && unit(w.confidence) && w.end > w.start,
                    "invalid timed word"
                );
                if primary {
                    ensure!(
                        w.start >= last - 0.05
                            && w.start >= cue.start - 0.05
                            && w.end <= cue.end + 0.05,
                        "word outside cue"
                    );
                } else {
                    ensure!(
                        w.start >= 0. && w.end <= duration + 0.25,
                        "secondary word outside track"
                    );
                }
                last = w.start;
            }
        }
    }
    Ok(Display {
        display_text: lyrics.display_text,
        status: q.status,
        synced: count > 0,
    })
}
