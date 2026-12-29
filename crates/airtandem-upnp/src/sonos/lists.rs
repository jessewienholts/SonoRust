//! Changing the queue and Sonos playlists.

use super::{CONTENT, Item, PLAYLISTS, QUEUE, describe};
use crate::{Error, Renderer, Result, xml::escape};

/// What an error says when a playlist isn't what it was when it was listed.
pub const PLAYLIST_CHANGED: &str = "the playlist has changed";

/// Adds at the end of a playlist.
const END: u32 = u32::MAX;

/// The title in a description, as it's written there. The speaker compares it to the letter.
fn title_of(didl: &str) -> Option<&str> {
    let start = didl.find("<dc:title>")?;
    let end = didl[start..].find("</dc:title>")? + start + "</dc:title>".len();
    Some(&didl[start..end])
}

impl Renderer {
    /// Adds something to the queue right after the current track, or at the start if the queue
    /// isn't what is playing. Streams can't be queued.
    pub fn play_next(&self, item: &Item) -> Result<()> {
        if !item.can_play() || item.is_stream() {
            return Err(Error::Invalid("it can't go in a queue".into()));
        }
        let place = self.queue_position()?.map_or(1, |current| current + 1);
        let args = [
            ("EnqueuedURI", item.uri.clone()),
            ("EnqueuedURIMetaData", describe(item)),
            ("DesiredFirstTrackNumberEnqueued", place.to_string()),
            ("EnqueueAsNext", "1".to_owned()),
        ];
        self.av("AddURIToQueue", &args).map(drop)
    }

    pub fn clear_queue(&self) -> Result<()> {
        self.av("RemoveAllTracksFromQueue", &[]).map(drop)
    }

    /// Moves track `from` of the queue, listed as `uri`, to place `to`. Both count from 1.
    pub fn move_in_queue(&self, from: usize, uri: &str, to: usize) -> Result<()> {
        self.check_queue(from, uri)?;
        // It is placed before a track, counted as they are now. Moving down that is the one after.
        let before = if to > from { to + 1 } else { to };
        let args = [
            ("StartingIndex", from.to_string()),
            ("NumberOfTracks", "1".to_owned()),
            ("InsertBefore", before.to_string()),
            ("UpdateID", "0".to_owned()),
        ];
        self.av("ReorderTracksInQueue", &args).map(drop)
    }

    /// Saves the queue as a new Sonos playlist.
    pub fn save_queue(&self, title: &str) -> Result<()> {
        self.av("SaveQueue", &[("Title", title.to_owned()), ("ObjectID", String::new())]).map(drop)
    }

    /// All Sonos playlists.
    pub fn playlists(&self) -> Result<Vec<Item>> {
        let (mut items, total) = self.browse(PLAYLISTS, 0)?;
        while items.len() < total {
            let more = self.browse(PLAYLISTS, items.len())?.0;
            if more.is_empty() {
                break;
            }
            items.extend(more);
        }
        Ok(items)
    }

    /// Makes an empty Sonos playlist, and returns its id.
    pub fn new_playlist(&self, title: &str) -> Result<String> {
        let args =
            [("Title", title.to_owned()), ("EnqueuedURI", String::new()), ("EnqueuedURIMetaData", String::new())];
        self.av("CreateSavedQueue", &args)?
            .remove("AssignedObjectID")
            .filter(|id| id.starts_with(PLAYLISTS))
            .ok_or_else(|| Error::Invalid("it didn't say which playlist it made".into()))
    }

    /// Adds something to the end of a Sonos playlist.
    pub fn add_to_playlist(&self, playlist: &str, item: &Item) -> Result<()> {
        if !item.can_play() || item.is_stream() {
            return Err(Error::Invalid("it can't go in a playlist".into()));
        }
        let args = [
            ("ObjectID", playlist.to_owned()),
            ("UpdateID", self.version(playlist)?),
            ("EnqueuedURI", item.uri.clone()),
            ("EnqueuedURIMetaData", describe(item)),
            ("AddAtIndex", END.to_string()),
        ];
        self.av("AddURIToSavedQueue", &args).map(drop)
    }

    /// Moves track `from` of a Sonos playlist, listed as `uri`, to place `to`, or takes it out if
    /// that is `None`. Both count from 1.
    pub fn change_playlist(&self, playlist: &str, from: usize, uri: &str, to: Option<usize>) -> Result<()> {
        // Before the check, so that a change in between makes the speaker refuse.
        let version = self.version(playlist)?;
        let found = self.browse(playlist, from.saturating_sub(1))?.0;
        if from == 0 || found.first().is_none_or(|item| item.uri != uri) {
            return Err(Error::Invalid(PLAYLIST_CHANGED.into()));
        }
        let args = [
            ("ObjectID", playlist.to_owned()),
            ("UpdateID", version),
            ("TrackList", (from - 1).to_string()),
            ("NewPositionList", to.map(|to| to.saturating_sub(1).to_string()).unwrap_or_default()),
        ];
        self.av("ReorderTracksInSavedQueue", &args).map(drop)
    }

    /// Deletes a Sonos playlist, if it still has the title it was listed with.
    pub fn delete_playlist(&self, playlist: &Item) -> Result<()> {
        if !playlist.id.starts_with(PLAYLISTS) {
            return Err(Error::Invalid("it isn't a playlist".into()));
        }
        if !self.playlists()?.iter().any(|p| p.id == playlist.id && p.title == playlist.title) {
            return Err(Error::Invalid(PLAYLIST_CHANGED.into()));
        }
        let args = [("ObjectID", playlist.id.clone())];
        self.send(&self.service_at(CONTENT.0, CONTENT.1)?, "DestroyObject", "", &args).map(drop)
    }

    /// Gives a favourite or a Sonos playlist another title.
    pub fn rename(&self, id: &str, title: &str) -> Result<()> {
        let didl = self.look(id, "BrowseMetadata")?.remove("Result").unwrap_or_default();
        let now = title_of(&didl).ok_or_else(|| Error::Invalid("it has no title".into()))?;
        let args = [
            ("ObjectID", id.to_owned()),
            ("CurrentTagValue", now.to_owned()),
            ("NewTagValue", format!("<dc:title>{}</dc:title>", escape(title))),
        ];
        self.send(&self.service_at(CONTENT.0, CONTENT.1)?, "UpdateObject", "", &args).map(drop)
    }

    /// The number that says how often a list has changed.
    fn version(&self, id: &str) -> Result<String> {
        let version = self.look(id, "BrowseDirectChildren")?.remove("UpdateID");
        version.ok_or_else(|| Error::Invalid("it didn't give the version of the playlist".into()))
    }

    fn look(&self, id: &str, flag: &str) -> Result<std::collections::HashMap<String, String>> {
        let args = [
            ("ObjectID", id.to_owned()),
            ("BrowseFlag", flag.to_owned()),
            ("Filter", "*".to_owned()),
            ("StartingIndex", "0".to_owned()),
            ("RequestedCount", "1".to_owned()),
            ("SortCriteria", String::new()),
        ];
        self.send(&self.service_at(CONTENT.0, CONTENT.1)?, "Browse", "", &args)
    }
}

/// Whether a list is the queue or a Sonos playlist, of which the order can change.
pub fn can_reorder(id: &str) -> bool {
    id == QUEUE || (id.starts_with(PLAYLISTS) && id != PLAYLISTS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_is_taken_as_it_is_written() {
        let didl =
            "<DIDL-Lite><item id=\"FV:2/1\"><dc:title>Rock &amp; Roll&apos;s</dc:title><res>x</res></item></DIDL-Lite>";
        assert_eq!(title_of(didl), Some("<dc:title>Rock &amp; Roll&apos;s</dc:title>"));
        assert_eq!(title_of("<item></item>"), None);
    }

    #[test]
    fn only_the_queue_and_playlists_have_an_order() {
        assert!(can_reorder("Q:0") && can_reorder("SQ:12"));
        assert!(!can_reorder("SQ:") && !can_reorder("FV:2") && !can_reorder("A:ALBUM"));
    }
}
