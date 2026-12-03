use super::{app_view::Command, interaction::Tool};
use gpui::{App, KeyBinding, Menu, MenuItem};
pub fn register_keys(cx: &mut App) {
    super::field::register_field_keys(cx);
    let context = Some("ArcadeEditor");
    let bindings = [
        ("space", Command::Play),
        ("1", Command::Tool(Tool::Select)),
        ("v", Command::Tool(Tool::Select)),
        ("a", Command::Tool(Tool::SelectForward)),
        ("escape", Command::CancelSelection),
        ("alt-up", Command::Nudge(1, 0)),
        ("alt-down", Command::Nudge(-1, 0)),
        ("alt-left", Command::Nudge(0, -1)),
        ("alt-right", Command::Nudge(0, 1)),
        ("2", Command::Tool(Tool::Tap)),
        ("3", Command::Tool(Tool::Hold)),
        ("4", Command::Tool(Tool::Eraser)),
        ("delete", Command::Delete),
        ("backspace", Command::Delete),
        ("up", Command::Step(1)),
        ("down", Command::Step(-1)),
        ("[", Command::SnapPrev),
        ("]", Command::SnapNext),
    ];
    cx.bind_keys(bindings.map(|(key, command)| KeyBinding::new(key, command, context)));
    for modifier in ["cmd", "ctrl"] {
        for (key, command) in [
            ("a", Command::SelectAllNotes),
            ("x", Command::CutNotes),
            ("c", Command::CopyNotes),
            ("v", Command::PasteNotes),
            ("s", Command::Save),
            ("shift-s", Command::SaveAs),
            ("e", Command::ExportVideo),
            ("o", Command::Open),
            ("n", Command::New),
            ("w", Command::Close),
            ("z", Command::Undo),
            ("shift-z", Command::Redo),
            ("y", Command::Redo),
        ] {
            cx.bind_keys([KeyBinding::new(
                &format!("{modifier}-{key}"),
                command,
                context,
            )]);
        }
    }
    cx.bind_keys([KeyBinding::new("cmd-q", Command::Close, context)]);
}

pub fn register_menus(cx: &mut App) {
    cx.set_menus(vec![
        Menu {
            name: "圆形街机谱面编辑器".into(),
            items: vec![MenuItem::action("退出编辑器", Command::Close)],
        },
        Menu {
            name: "文件".into(),
            items: vec![
                MenuItem::action("新建（导入音频）", Command::New),
                MenuItem::action("打开工程", Command::Open),
                MenuItem::action("保存", Command::Save),
                MenuItem::action("另存为", Command::SaveAs),
                MenuItem::separator(),
                MenuItem::action("导出谱面确认视频…", Command::ExportVideo),
                MenuItem::separator(),
                MenuItem::action("关闭窗口", Command::Close),
            ],
        },
        Menu {
            name: "编辑".into(),
            items: vec![
                MenuItem::action("撤销", Command::Undo),
                MenuItem::action("重做", Command::Redo),
                MenuItem::separator(),
                MenuItem::action("剪切选中音符", Command::CutNotes),
                MenuItem::action("复制选中音符", Command::CopyNotes),
                MenuItem::action("粘贴到播放头", Command::PasteNotes),
                MenuItem::action("全选音符", Command::SelectAllNotes),
                MenuItem::action("向后选择工具", Command::Tool(Tool::SelectForward)),
                MenuItem::submenu(Menu {
                    name: "微调选中音符".into(),
                    items: vec![
                        MenuItem::action("向上移一格（更晚）", Command::Nudge(1, 0)),
                        MenuItem::action("向下移一格（更早）", Command::Nudge(-1, 0)),
                        MenuItem::action("向左移一轨", Command::Nudge(0, -1)),
                        MenuItem::action("向右移一轨", Command::Nudge(0, 1)),
                    ],
                }),
                MenuItem::separator(),
                MenuItem::action("测量 BPM", Command::MeasureBpm),
            ],
        },
    ]);
}
