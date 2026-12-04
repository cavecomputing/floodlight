//! What a group is playing, read (never changed) from its coordinator over the UPnP services
//! every Sonos serves on port 1400: AVTransport's GetTransportInfo for the state, GetPositionInfo
//! for the track and its source, GetMediaInfo for a radio station's name, and
//! GroupRenderingControl's GetGroupVolume and GetGroupMute for the group's volume. They go to the
//! coordinator because a member answers GetTransportInfo with `PLAYING` whatever its group does,
//! and the group volume answers only there.

use super::discover::soap;
use super::topology::element;
use std::net::Ipv4Addr;
use ureq::Agent;

const TRANSPORT: (&str, &str) = ("/MediaRenderer/AVTransport/Control", "AVTransport");
const GROUP_VOLUME: (&str, &str) = (
    "/MediaRenderer/GroupRenderingControl/Control",
    "GroupRenderingControl",
);

/// A group's playback.
#[derive(Debug, PartialEq)]
pub struct Playing {
    /// `playing`, `paused`, `stopped`, `starting` or `nothing queued`.
    pub state: String,
    /// `Song — Artist`, a station, `tv` or `line-in`; empty when it doesn't say.
    pub track: String,
    pub volume: Option<u16>,
    pub muted: bool,
}

impl Playing {
    /// `playing · Song — Artist · volume 25`, `muted` in place of the volume.
    pub fn words(&self) -> String {
        let mut words = vec![self.state.clone()];
        if !self.track.is_empty() {
            words.push(self.track.clone());
        }
        match (self.muted, self.volume) {
            (true, _) => words.push("muted".to_string()),
            (false, Some(volume)) => words.push(format!("volume {volume}")),
            (false, None) => {}
        }
        words.join(" · ")
    }
}

/// The group the speaker at `coordinator` leads; None when it doesn't answer the transport.
pub fn read(agent: &Agent, coordinator: Ipv4Addr) -> Option<Playing> {
    let ask = |(path, service): (&str, &str), action: &str| {
        soap(
            agent,
            coordinator,
            path,
            service,
            action,
            "<InstanceID>0</InstanceID>",
        )
    };
    let state = ask(TRANSPORT, "GetTransportInfo")?;
    let position = ask(TRANSPORT, "GetPositionInfo").unwrap_or_default();
    let media = ask(TRANSPORT, "GetMediaInfo").unwrap_or_default();
    let volume = ask(GROUP_VOLUME, "GetGroupVolume").unwrap_or_default();
    let mute = ask(GROUP_VOLUME, "GetGroupMute").unwrap_or_default();
    Some(Playing {
        state: state_words(&element(&state, "CurrentTransportState").unwrap_or_default()),
        track: track(&position, &media),
        volume: element(&volume, "CurrentVolume").and_then(|volume| volume.parse().ok()),
        muted: element(&mute, "CurrentMute").as_deref() == Some("1"),
    })
}

/// The transport's state in the words the app would use.
pub fn state_words(state: &str) -> String {
    match state {
        "PLAYING" => "playing",
        "PAUSED_PLAYBACK" => "paused",
        "STOPPED" => "stopped",
        "TRANSITIONING" => "starting",
        "NO_MEDIA_PRESENT" => "nothing queued",
        "" => "—",
        other => return other.to_lowercase(),
    }
    .to_string()
}

/// What is playing, from GetPositionInfo's and GetMediaInfo's answers: the TV or line-in by the
/// track's address; else a stream's own words (a radio station sends `Artist - Song` there),
/// the track's title and artist, or the station's name.
pub fn track(position: &str, media: &str) -> String {
    let uri = element(position, "TrackURI").unwrap_or_default();
    if uri.starts_with("x-sonos-htastream:") {
        return "tv".to_string();
    }
    if uri.starts_with("x-rincon-stream:") {
        return "line-in".to_string();
    }
    // The metadata is DIDL-Lite XML, escaped inside the answer; `element` unescapes it once.
    let metadata = element(position, "TrackMetaData").unwrap_or_default();
    let field = |name| element(&metadata, name).filter(|value| !value.is_empty());
    let station = element(media, "CurrentURIMetaData")
        .and_then(|metadata| element(&metadata, "dc:title"))
        .filter(|title| !title.is_empty());
    match (
        field("r:streamContent"),
        field("dc:title"),
        field("dc:creator"),
    ) {
        (Some(stream), _, _) => match station {
            Some(station) => format!("{station}: {stream}"),
            None => stream,
        },
        (None, Some(title), Some(artist)) => format!("{title} — {artist}"),
        (None, Some(title), None) => title,
        (None, None, _) => station.unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A GetPositionInfo answer with `didl` as its track metadata, escaped as speakers send it.
    fn position(uri: &str, didl: &str) -> String {
        let escaped = didl
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;");
        format!(
            "<u:GetPositionInfoResponse><Track>1</Track><TrackMetaData>{escaped}</TrackMetaData>\
             <TrackURI>{uri}</TrackURI></u:GetPositionInfoResponse>"
        )
    }

    #[test]
    fn reads_a_song() {
        let didl = r#"<DIDL-Lite xmlns:dc="http://purl.org/dc/elements/1.1/"><item id="-1">
            <dc:title>Song &amp; Dance</dc:title><dc:creator>Band</dc:creator>
            <upnp:album>Album</upnp:album></item></DIDL-Lite>"#;
        let answer = position("x-sonos-spotify:spotify%3atrack%3a1", didl);
        assert_eq!(track(&answer, ""), "Song & Dance — Band");
    }

    #[test]
    fn reads_the_tv_and_line_in() {
        let tv = position("x-sonos-htastream:RINCON_A01400:spdif", "");
        assert_eq!(track(&tv, ""), "tv");
        let line_in = position("x-rincon-stream:RINCON_E01400", "");
        assert_eq!(track(&line_in, ""), "line-in");
    }

    #[test]
    fn reads_a_radio_station() {
        let didl = "<DIDL-Lite><item><dc:title>x-sonosapi-stream:s1234</dc:title>\
                    <r:streamContent>Artist - Song</r:streamContent></item></DIDL-Lite>";
        let answer = position("x-sonosapi-stream:s1234", didl);
        let media = "<CurrentURIMetaData>&lt;DIDL-Lite&gt;&lt;item&gt;&lt;dc:title&gt;Radio One\
                     &lt;/dc:title&gt;&lt;/item&gt;&lt;/DIDL-Lite&gt;</CurrentURIMetaData>";
        assert_eq!(track(&answer, media), "Radio One: Artist - Song");
        // Between songs a station sends no stream words, just its name.
        let quiet = position(
            "x-sonosapi-stream:s1234",
            "<DIDL-Lite><item></item></DIDL-Lite>",
        );
        assert_eq!(track(&quiet, media), "Radio One");
    }

    #[test]
    fn says_nothing_for_an_empty_queue() {
        let answer = "<TrackMetaData>NOT_IMPLEMENTED</TrackMetaData><TrackURI></TrackURI>";
        assert_eq!(track(answer, ""), "");
        assert_eq!(state_words("NO_MEDIA_PRESENT"), "nothing queued");
        assert_eq!(state_words("PAUSED_PLAYBACK"), "paused");
    }

    #[test]
    fn words_put_mute_in_place_of_volume() {
        let mut playing = Playing {
            state: "playing".into(),
            track: "tv".into(),
            volume: Some(25),
            muted: false,
        };
        assert_eq!(playing.words(), "playing · tv · volume 25");
        playing.muted = true;
        assert_eq!(playing.words(), "playing · tv · muted");
    }
}
