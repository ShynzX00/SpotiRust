use std::sync::Arc;
use tokio::sync::mpsc;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::playback::{AuthStatus, PlaybackEvent, PlaybackState};

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct PlayerState {
    pub title: String,
    pub artist: String,
    pub album_art_url: String,
    pub is_playing: bool,
    pub progress_ms: u64,
    pub duration_ms: u64,
    pub is_ad: bool,
    pub authenticated: bool,
    pub volume: f32,
}

impl Default for PlayerState {
    fn default() -> Self {
        Self {
            title: String::new(),
            artist: String::new(),
            album_art_url: String::new(),
            is_playing: false,
            progress_ms: 0,
            duration_ms: 0,
            is_ad: false,
            authenticated: false,
            volume: 0.7,
        }
    }
}

impl PlayerState {
    pub fn apply_playback_state(&mut self, state: &PlaybackState) {
        self.title = state.title.clone();
        self.artist = state.artist.clone();
        self.album_art_url = state.album_art_url.clone();
        self.is_playing = state.is_playing;
        self.progress_ms = state.position_ms;
        self.duration_ms = state.duration_ms;
        self.is_ad = state.is_ad;
        self.authenticated = matches!(state.auth_status, AuthStatus::SignedIn);
    }

    pub fn apply_event(&mut self, event: &PlaybackEvent) {
        match event {
            PlaybackEvent::StateChanged(state) => self.apply_playback_state(state),
            PlaybackEvent::AuthChanged(status) => {
                self.authenticated = matches!(status, AuthStatus::SignedIn);
            }
            PlaybackEvent::Error(err) => {
                eprintln!("Playback engine error: {err}");
            }
        }
    }
}

pub type SharedState = Arc<Mutex<PlayerState>>;

pub trait CommandSink: Send + Sync {
    fn send(&self, cmd: String);
}

#[derive(Clone)]
pub struct ChannelCommandSink {
    tx: mpsc::UnboundedSender<String>,
}

impl CommandSink for ChannelCommandSink {
    fn send(&self, cmd: String) {
        let _ = self.tx.send(cmd);
    }
}

pub fn new_shared_state() -> (SharedState, Arc<dyn CommandSink>, mpsc::UnboundedReceiver<String>) {
    let state = Arc::new(Mutex::new(PlayerState::default()));
    let (tx, rx) = mpsc::unbounded_channel();
    let sink: Arc<dyn CommandSink> = Arc::new(ChannelCommandSink { tx });
    (state, sink, rx)
}
