use serde::Deserialize;
use std::rc::Rc;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

pub(super) fn fold(value: &str) -> String {
    value
        .nfd()
        .filter(|c| !is_combining_mark(*c))
        .flat_map(char::to_lowercase)
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[derive(Clone, Deserialize)]
pub(super) struct Item {
    pub id: String,
    pub title: String,
    pub status: String,
    pub source_type: String,
    pub source_url: Option<String>,
    pub author: Option<String>,
    pub published_at: Option<String>,
    pub uploaded_at: f64,
    pub total_duration: f64,
    pub segment_count: usize,
    pub ready_segment_count: Option<usize>,
    pub listened_seconds: Option<f64>,
    pub listened_at: Option<f64>,
    #[serde(default)]
    pub quality_warnings: Vec<String>,
}

impl Item {
    pub fn title(&self) -> &str {
        if self.title.is_empty() {
            "Untitled"
        } else {
            &self.title
        }
    }

    pub fn source(&self) -> &'static str {
        match self.source_type.to_ascii_lowercase().as_str() {
            "html" | "htm" | "web" => "Web page",
            "pdf" => "PDF",
            "text" | "txt" | "markdown" | "md" => "Text",
            _ => "",
        }
    }

    pub fn noun(&self) -> &'static str {
        match self.source() {
            "PDF" => "PDF",
            "Text" => "file",
            _ => "page",
        }
    }

    pub fn original(&self) -> Option<web_sys::Url> {
        web_sys::Url::new(self.source_url.as_deref()?)
            .ok()
            .filter(|u| matches!(u.protocol().as_str(), "http:" | "https:"))
    }

    pub fn byline(&self) -> String {
        self.author
            .clone()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                self.original()
                    .map(|u| u.hostname().trim_start_matches("www.").to_owned())
                    .unwrap_or_default()
            })
    }

    pub fn subtitle(&self) -> String {
        [self.byline().as_str(), self.source()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
    }

    pub fn status_label(&self) -> (&'static str, String) {
        match self.status.as_str() {
            "ready" => ("ready", "Ready".into()),
            "processing" => (
                "progress",
                match self.ready_segment_count {
                    Some(ready) if self.segment_count > 0 => format!(
                        "Not ready · {ready} of {} parts narrated",
                        self.segment_count
                    ),
                    _ => "Not ready · narrating".into(),
                },
            ),
            "failed" => (
                "failed",
                format!("Needs attention · couldn’t read the {}", self.noun()),
            ),
            _ => ("waiting", "Not ready · waiting to start".into()),
        }
    }

    pub fn progress(&self, local: Option<&Progress>) -> Progress {
        let server = Progress {
            position: self.listened_seconds.unwrap_or_default(),
            at: self.listened_at.unwrap_or_default(),
        };
        local
            .copied()
            .filter(|p| p.at >= server.at)
            .unwrap_or(server)
    }

    pub fn finished(&self, progress: Progress) -> bool {
        self.status == "ready"
            && self.total_duration > 0.
            && progress.position > 0.
            && progress.position >= self.total_duration - 0.75
    }

    pub fn started(&self, progress: Progress) -> bool {
        self.total_duration > 0. && progress.position >= 1. && !self.finished(progress)
    }
}

#[derive(Clone, Copy)]
pub(super) struct Progress {
    pub position: f64,
    pub at: f64,
}

#[derive(Deserialize)]
pub(super) struct Segment {
    pub segment_index: usize,
    pub kind: String,
    pub text: String,
    #[serde(default)]
    pub heading_path: Vec<String>,
    pub status: String,
    pub duration: f64,
}

impl Segment {
    pub fn playable(&self) -> bool {
        self.status == "ready" && self.duration > 0.
    }

    pub fn depth(&self) -> usize {
        self.heading_path.len().max(1)
    }
}

#[derive(Deserialize)]
pub(super) struct Image {
    pub src: String,
    #[serde(default)]
    pub alt: String,
    #[serde(default)]
    pub figure: String,
}

#[derive(Clone, Copy, Default, Deserialize)]
pub(super) struct Place {
    pub segment_index: usize,
    pub position: f64,
    pub revision: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ResumeError {
    Load,
    Conflict,
}

// Segment indices in the API can have gaps. All offsets into this vector
// use the array position, never the server's segment_index.
pub(super) struct Article {
    pub item: Item,
    pub segments: Vec<Segment>,
    pub headings: Vec<usize>,
    pub title_heading: bool,
}

impl Article {
    pub fn new(mut item: Item, segments: Vec<Segment>) -> Self {
        item.ready_segment_count = Some(segments.iter().filter(|s| s.playable()).count());
        item.segment_count = segments.len();
        let title_heading = segments
            .first()
            .is_some_and(|s| s.kind == "heading" && fold(&s.text) == fold(&item.title));
        let headings = segments
            .iter()
            .enumerate()
            .skip(usize::from(title_heading))
            .filter_map(|(i, s)| (s.kind == "heading").then_some(i))
            .collect();
        Self {
            item,
            segments,
            headings,
            title_heading,
        }
    }

    pub fn playable_from(&self, start: usize) -> Option<usize> {
        (start..self.segments.len()).find(|&i| self.segments[i].playable())
    }
}

// Opening a second article never changes the player. Reading and narration
// share the same text but have independent cursors until the listener presses Play.
#[derive(Clone)]
pub(super) struct Session {
    pub article: Rc<Article>,
    pub index: usize,
    pub position: f64,
    pub resume_error: Option<ResumeError>,
    pub duration_warning: Option<(f64, f64)>,
    // Last entry is the total. Equal adjacent offsets denote unnarrated text.
    offsets: Rc<Vec<f64>>,
}

impl Session {
    pub fn new(article: Article, place: Result<Place, ResumeError>) -> Self {
        let resume_error = place.err();
        let place = place.unwrap_or_default();
        let mut offsets = Vec::with_capacity(article.segments.len() + 1);
        let mut elapsed = 0.;
        for s in &article.segments {
            offsets.push(elapsed);
            if s.playable() {
                elapsed += s.duration;
            }
        }
        offsets.push(elapsed);
        let restored = article
            .segments
            .iter()
            .position(|s| s.segment_index == place.segment_index && s.playable());
        let index = restored
            .or_else(|| article.playable_from(0))
            .unwrap_or_default();
        let position = restored.map_or(0., |i| {
            place.position.clamp(0., article.segments[i].duration)
        });
        Self {
            article: Rc::new(article),
            index,
            position,
            offsets: Rc::new(offsets),
            resume_error,
            duration_warning: None,
        }
    }

    pub fn id(&self) -> &str {
        &self.article.item.id
    }
    pub fn total(&self) -> f64 {
        self.offsets.last().copied().unwrap_or_default()
    }
    pub fn segment(&self) -> Option<&Segment> {
        self.article.segments.get(self.index)
    }
    pub fn absolute(&self) -> f64 {
        self.offset(self.index) + self.position
    }
    pub fn offset(&self, index: usize) -> f64 {
        self.offsets[index]
    }
    pub fn duration(&self) -> f64 {
        self.offsets[self.index + 1] - self.offsets[self.index]
    }
    pub fn can_play(&self) -> bool {
        self.total() > 0. && self.resume_error.is_none()
    }

    pub fn finished(&self) -> bool {
        self.absolute() > 0. && self.absolute() >= self.total() - 0.75
    }

    // While a job is processing, a refresh can fill in gaps in narration
    // without changing the length of the segment list. Follow the media ID.
    pub fn retain_cursor(&mut self, old: &Session) -> bool {
        let Some(segment) = old.segment() else {
            return false;
        };
        let Some(index) = self
            .article
            .segments
            .iter()
            .position(|s| s.segment_index == segment.segment_index && s.playable())
        else {
            return false;
        };
        self.index = index;
        self.position = old.position;
        if old.duration_warning.is_some() {
            let mut elapsed = 0.;
            let mut previous = old
                .article
                .segments
                .iter()
                .enumerate()
                .filter(|(_, s)| s.playable())
                .peekable();
            let offsets = Rc::make_mut(&mut self.offsets);
            for (i, s) in self.article.segments.iter().enumerate() {
                offsets[i] = elapsed;
                if !s.playable() {
                    continue;
                }
                while previous
                    .peek()
                    .is_some_and(|(_, p)| p.segment_index < s.segment_index)
                {
                    previous.next();
                }
                elapsed += match previous.peek() {
                    Some((j, p))
                        if p.segment_index == s.segment_index && p.duration == s.duration =>
                    {
                        old.offset(*j + 1) - old.offset(*j)
                    }
                    _ => s.duration,
                }
            }
            offsets[self.article.segments.len()] = elapsed;
            self.duration_warning = old.duration_warning;
        }
        true
    }

    pub fn correct_duration(&mut self, decoded: f64) {
        let old = self.duration();
        if decoded.is_finite() && decoded > 0. && (decoded - old).abs() > 0.25 {
            for offset in &mut Rc::make_mut(&mut self.offsets)[self.index + 1..] {
                *offset += decoded - old;
            }
            self.duration_warning = Some((old, decoded));
        }
    }

    pub fn seek(&mut self, absolute: f64) {
        if !self.can_play() {
            return;
        }
        let absolute = absolute.clamp(0., self.total());
        self.index = if absolute >= self.total() {
            self.article
                .segments
                .iter()
                .rposition(Segment::playable)
                .unwrap_or_default()
        } else {
            self.offsets
                .partition_point(|&t| t <= absolute)
                .saturating_sub(1)
        };
        self.position = absolute - self.offset(self.index);
    }

    pub fn heading(&self) -> Option<&Segment> {
        let i = self.article.headings.partition_point(|&i| i <= self.index);
        i.checked_sub(1)
            .map(|j| &self.article.segments[self.article.headings[j]])
    }

    pub fn section_starts(&self) -> impl DoubleEndedIterator<Item = usize> + '_ {
        self.article
            .headings
            .iter()
            .filter_map(|&i| self.article.playable_from(i))
    }
}
