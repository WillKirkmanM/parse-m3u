use clap::Parser;
use std::fmt::{self, Display};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[derive(Parser)]
#[command(version, about)]
struct Args {
    file: PathBuf,
}

#[derive(Debug, PartialEq)]
struct Track {
    duration: Option<f64>,
    title: Option<String>,
    location: String,
}

#[derive(Debug, PartialEq)]
struct Playlist {
    extended: bool,
    tracks: Vec<Track>,
}

#[derive(Debug, PartialEq)]
struct ParseError {
    line: usize,
    message: String,
}

impl ParseError {
    fn new(line: usize, message: impl Into<String>) -> Self {
        Self {
            line,
            message: message.into(),
        }
    }
}

impl Display for ParseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "line {}: {}", self.line, self.message)
    }
}

fn parse_extinf(line: &str, line_number: usize) -> Result<(f64, String), ParseError> {
    let value = line
        .strip_prefix("#EXTINF:")
        .ok_or_else(|| ParseError::new(line_number, "malformed #EXTINF directive"))?;
    let (duration, title) = value
        .split_once(',')
        .ok_or_else(|| ParseError::new(line_number, "#EXTINF requires a duration and title"))?;
    let duration = duration
        .trim()
        .parse::<f64>()
        .map_err(|_| ParseError::new(line_number, "invalid #EXTINF duration"))?;

    if !duration.is_finite() {
        return Err(ParseError::new(
            line_number,
            "#EXTINF duration must be finite",
        ));
    }

    let title = title.trim();
    if title.is_empty() {
        return Err(ParseError::new(line_number, "#EXTINF title is empty"));
    }

    Ok((duration, title.to_owned()))
}

fn parse_playlist(input: &str) -> Result<Playlist, ParseError> {
    let mut playlist = Playlist {
        extended: false,
        tracks: Vec::new(),
    };
    let mut pending: Option<(usize, f64, String)> = None;

    for (index, raw_line) in input.lines().enumerate() {
        let line_number = index + 1;
        let line = raw_line.trim();

        if line.is_empty() {
            continue;
        }

        if line == "#EXTM3U" {
            if line_number != 1 {
                return Err(ParseError::new(
                    line_number,
                    "#EXTM3U header must be on the first line",
                ));
            }
            if pending.is_some() || !playlist.tracks.is_empty() || playlist.extended {
                return Err(ParseError::new(line_number, "duplicate #EXTM3U header"));
            }
            playlist.extended = true;
            continue;
        }

        if line.starts_with("#EXTM3U") {
            return Err(ParseError::new(line_number, "malformed #EXTM3U header"));
        }

        if line.starts_with("#EXTINF") {
            if pending.is_some() {
                return Err(ParseError::new(
                    line_number,
                    "#EXTINF encountered before the previous media location",
                ));
            }
            let (duration, title) = parse_extinf(line, line_number)?;
            pending = Some((line_number, duration, title));
            continue;
        }

        if line.starts_with('#') {
            continue;
        }

        let (duration, title) = match pending.take() {
            Some((_, duration, title)) => (Some(duration), Some(title)),
            None => (None, None),
        };
        playlist.tracks.push(Track {
            duration,
            title,
            location: line.to_owned(),
        });
    }

    if let Some((line, _, _)) = pending {
        return Err(ParseError::new(
            line,
            "orphaned #EXTINF without a media location",
        ));
    }

    Ok(playlist)
}

fn read_playlist(path: &Path) -> Result<Playlist, String> {
    let bytes = fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let input = String::from_utf8(bytes).map_err(|error| {
        format!(
            "{}: invalid UTF-8 at byte {}",
            path.display(),
            error.utf8_error().valid_up_to()
        )
    })?;
    parse_playlist(&input).map_err(|error| format!("{}: {error}", path.display()))
}

fn format_duration(duration: f64) -> String {
    if duration.fract() == 0.0 {
        format!("{duration:.0}")
    } else {
        duration.to_string()
    }
}

fn print_playlist(playlist: &Playlist) {
    println!(
        "format: {}",
        if playlist.extended {
            "extended"
        } else {
            "basic"
        }
    );
    println!("tracks: {}", playlist.tracks.len());

    for (index, track) in playlist.tracks.iter().enumerate() {
        let duration = track
            .duration
            .map(format_duration)
            .unwrap_or_else(|| "unknown".to_owned());
        let title = track.title.as_deref().unwrap_or("unknown");
        println!(
            "{}: duration={} title={:?} location={:?}",
            index + 1,
            duration,
            title,
            track.location
        );
    }
}

fn main() -> ExitCode {
    let args = Args::parse();
    match read_playlist(&args.file) {
        Ok(playlist) => {
            print_playlist(&playlist);
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_extended_and_basic_tracks() {
        let playlist = parse_playlist(
            "#EXTM3U\n#EXTINF:123,Sample Artist - Sample Title\nmusic/sample.mp3\n# A comment\nhttps://example.com/live-stream\n",
        )
        .unwrap();

        assert!(playlist.extended);
        assert_eq!(playlist.tracks.len(), 2);
        assert_eq!(playlist.tracks[0].duration, Some(123.0));
        assert_eq!(
            playlist.tracks[0].title.as_deref(),
            Some("Sample Artist - Sample Title")
        );
        assert_eq!(
            playlist.tracks[1].location,
            "https://example.com/live-stream"
        );
    }

    #[test]
    fn rejects_invalid_duration() {
        let error =
            parse_playlist("#EXTM3U\n#EXTINF:not-a-number,Broken Track\nmusic/broken.mp3\n")
                .unwrap_err();

        assert_eq!(error, ParseError::new(2, "invalid #EXTINF duration"));
    }

    #[test]
    fn rejects_orphaned_metadata() {
        let error = parse_playlist("#EXTINF:42,Lost Track\n# comment\n").unwrap_err();

        assert_eq!(
            error,
            ParseError::new(1, "orphaned #EXTINF without a media location")
        );
    }

    #[test]
    fn rejects_misplaced_header() {
        let error = parse_playlist("track.mp3\n#EXTM3U\n").unwrap_err();

        assert_eq!(
            error,
            ParseError::new(2, "#EXTM3U header must be on the first line")
        );
    }
}
