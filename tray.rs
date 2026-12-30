use crate::ipc::CommandTx;
use crate::playback::PlaybackCommand;
use tray_icon::{
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    Icon, TrayIcon, TrayIconBuilder,
};

pub struct TrayManager {
    _tray: TrayIcon,
    _menu_event_thread: Option<std::thread::JoinHandle<()>>,
}

impl TrayManager {
    pub fn new(cmd_tx: &CommandTx) -> Self {
        let menu = Menu::new();

        let show_item = MenuItem::new("Show Window", true, None);
        let play_pause_item = MenuItem::new("Play / Pause", true, None);
        let next_item = MenuItem::new("Next", true, None);
        let prev_item = MenuItem::new("Previous", true, None);
        let sep = PredefinedMenuItem::separator();
        let quit_item = MenuItem::new("Quit SpotiRust", true, None);

        let _ = menu.append(&show_item);
        let _ = menu.append(&play_pause_item);
        let _ = menu.append(&next_item);
        let _ = menu.append(&prev_item);
        let _ = menu.append(&sep);
        let _ = menu.append(&quit_item);

        let icon = build_icon();

        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("SpotiRust - Background Audio")
            .with_icon(icon.unwrap_or_else(|| {
                Icon::from_rgba(vec![0, 0, 0, 0], 1, 1).unwrap()
            }))
            .build()
            .expect("Failed to create tray icon");

        // Spawn menu event handler thread.
        let tx = cmd_tx.clone();
        let play_id = play_pause_item.id().clone();
        let next_id = next_item.id().clone();
        let prev_id = prev_item.id().clone();
        let quit_id = quit_item.id().clone();
        let menu_event_thread = std::thread::spawn(move || {
            let receiver = MenuEvent::receiver();
            loop {
                if let Ok(event) = receiver.recv() {
                    let _ = match event.id {
                        id if id == play_id => tx.send(PlaybackCommand::TogglePlay),
                        id if id == next_id => tx.send(PlaybackCommand::Next),
                        id if id == prev_id => tx.send(PlaybackCommand::Prev),
                        id if id == quit_id => {
                            std::process::exit(0);
                        }
                        _ => Ok(()),
                    };
                }
            }
        });

        Self {
            _tray: tray,
            _menu_event_thread: Some(menu_event_thread),
        }
    }
}

fn build_icon() -> Option<Icon> {
    const SIZE: u32 = 32;
    let mut rgba = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    let cx = SIZE as f32 / 2.0;
    let cy = SIZE as f32 / 2.0;
    let r = SIZE as f32 / 2.0 - 2.0;
    for y in 0..SIZE {
        for x in 0..SIZE {
            let dx = x as f32 - cx;
            let dy = y as f32 - cy;
            let d = (dx * dx + dy * dy).sqrt();
            if d <= r {
                rgba.extend_from_slice(&[30, 215, 96, 255]);
            } else {
                rgba.extend_from_slice(&[0, 0, 0, 0]);
            }
        }
    }
    Icon::from_rgba(rgba, SIZE, SIZE).ok()
}
