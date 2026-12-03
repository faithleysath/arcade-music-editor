use arcade_music_editor::ui::{Editor, load_project, register_keys, register_menus};
use gpui::{prelude::*, *};
use std::path::PathBuf;

fn main() -> anyhow::Result<()> {
    let path = std::env::args_os().nth(1).map(PathBuf::from);
    let song = match path.as_deref() {
        Some(path) => load_project(path)?,
        None => Editor::demo_song()?,
    };
    Application::new().run(move |cx| {
        register_keys(cx);
        register_menus(cx);
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit()
            }
        })
        .detach();
        let available = cx
            .primary_display()
            .map(|d| d.bounds().size)
            .unwrap_or(size(px(1360.), px(840.)));
        let dimensions = size(
            px(1320.).min(available.width),
            px(760.).min((available.height - px(64.)).max(px(450.))),
        );
        let bounds = Bounds::centered(None, dimensions, cx);
        let window = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(740.), px(450.))),
                ..Default::default()
            },
            move |w, cx| {
                cx.new(|cx| {
                    let mut editor = Editor::new(song, w, cx);
                    if let Some(path) = path {
                        editor.mark_open_path(path);
                    }
                    editor
                })
            },
        );
        match window {
            Ok(_) => cx.activate(true),
            Err(error) => {
                eprintln!("无法创建编辑器窗口：{error:#}");
                std::process::exit(1);
            }
        }
    });
    Ok(())
}
