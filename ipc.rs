use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use crate::playback::PlaybackCommand;

#[derive(Debug, Clone)]
pub enum JsCommand {
    TogglePlay,
    Next,
    Prev,
    Seek(f32),
    SetVolume(f32),
}

impl From<JsCommand> for PlaybackCommand {
    fn from(cmd: JsCommand) -> Self {
        match cmd {
            JsCommand::TogglePlay => PlaybackCommand::TogglePlay,
            JsCommand::Next => PlaybackCommand::Next,
            JsCommand::Prev => PlaybackCommand::Prev,
            JsCommand::Seek(pos) => PlaybackCommand::Seek {
                position_ms: (pos.max(0.0) * 1000.0).round() as u64,
            },
            JsCommand::SetVolume(vol) => PlaybackCommand::SetVolume { volume: vol },
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InboundMessage {
    StateUpdate(StateUpdate),
    PlayerReady(PlayerReady),
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct StateUpdate {
    pub title: String,
    pub artist: String,
    pub album_art_url: String,
    pub is_playing: bool,
    pub progress_ms: u64,
    pub duration_ms: u64,
    pub is_ad: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PlayerReady {
    pub authenticated: bool,
}

pub type CommandTx = mpsc::UnboundedSender<PlaybackCommand>;
pub type CommandRx = mpsc::UnboundedReceiver<PlaybackCommand>;

pub fn command_channel() -> (CommandTx, CommandRx) {
    mpsc::unbounded_channel()
}
