use crate::ipc::CommandTx;
use souvlaki::{
    MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig,
    SeekDirection,
};
use crate::playback::PlaybackCommand;
use crate::player::PlayerState;

pub fn init_media_controls(cmd_tx: &CommandTx) -> MediaControls {
    let config = PlatformConfig {
        dbus_name: "spoti_rust",
        display_name: "SpotiRust",
        hwnd: None,
    };
    let mut controls = MediaControls::new(config).expect("Failed to initialize media controls");

    let tx = cmd_tx.clone();
    let _ = controls.attach(move |event| {
        let _ = match event {
            MediaControlEvent::Play | MediaControlEvent::Pause | MediaControlEvent::Toggle => {
                tx.send(PlaybackCommand::TogglePlay)
            }
            MediaControlEvent::Next => tx.send(PlaybackCommand::Next),
            MediaControlEvent::Previous => tx.send(PlaybackCommand::Prev),
            MediaControlEvent::Stop => tx.send(PlaybackCommand::TogglePlay),
            MediaControlEvent::Seek(dir) => {
                let delta = match dir {
                    SeekDirection::Forward => 5000u64,
                    SeekDirection::Backward => 5000u64,
                };
                // Seek is relative; we'd need current position. For now, send TogglePlay.
                // TODO: Implement relative seek via engine state.
                tx.send(PlaybackCommand::TogglePlay)
            }
            MediaControlEvent::SeekBy(dir, secs) => {
                // TODO: Implement relative seek via engine state.
                let _ = (dir, secs);
                tx.send(PlaybackCommand::TogglePlay)
            }
            MediaControlEvent::SetPosition(MediaPosition(pos)) => {
                tx.send(PlaybackCommand::Seek { position_ms: pos.as_secs() * 1000 })
            }
            MediaControlEvent::SetVolume(v) => {
                tx.send(PlaybackCommand::SetVolume { volume: v as f32 })
            }
            MediaControlEvent::OpenUri(_) => Ok(()),
            MediaControlEvent::Raise => Ok(()),
            MediaControlEvent::Quit => {
                std::process::exit(0);
            }
        };
    });

    controls
}

pub fn update_metadata(controls: &mut MediaControls, state: &PlayerState) {
    let _ = controls.set_metadata(MediaMetadata {
        title: Some(&state.title),
        artist: Some(&state.artist),
        album: Some("Spotify"),
        duration: Some(std::time::Duration::from_millis(state.duration_ms)),
        cover_url: Some(&state.album_art_url),
    });

    let playback = if state.is_playing {
        MediaPlayback::Playing { progress: Some(MediaPosition(std::time::Duration::from_millis(state.progress_ms))) }
    } else {
        MediaPlayback::Paused { progress: Some(MediaPosition(std::time::Duration::from_millis(state.progress_ms))) }
    };
    let _ = controls.set_playback(playback);
}
