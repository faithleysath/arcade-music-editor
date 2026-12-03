use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context as _, Result};
use gpui::{
    AppContext, AsyncWindowContext, Context, PromptButton, PromptLevel, WeakEntity, Window,
};
use rfd::AsyncFileDialog;

use super::app_view::{Command, Editor};
use crate::{
    audio::{AudioData, Engine, decode},
    model::ChartData,
    project::Project,
};

const AUDIO_EXTENSIONS: &[&str] = &[
    "wav", "wave", "mp3", "ogg", "oga", "flac", "m4a", "mp4", "aac", "adts",
];

pub(super) struct FileState {
    encoded: Arc<Vec<u8>>,
    saved_chart: Option<Arc<ChartData>>,
    path: Option<PathBuf>,
    pub(super) dirty: bool,
    pub(super) busy: bool,
}

fn same_chart(a: &Arc<ChartData>, b: &Arc<ChartData>) -> bool {
    Arc::ptr_eq(a, b) || **a == **b
}

impl FileState {
    pub(super) fn new(encoded: Vec<u8>, chart: Arc<ChartData>) -> Self {
        Self {
            encoded: Arc::new(encoded),
            saved_chart: Some(chart),
            path: None,
            dirty: false,
            busy: false,
        }
    }

    pub(super) fn update_dirty(&mut self, chart: &Arc<ChartData>) {
        self.dirty = self
            .saved_chart
            .as_ref()
            .is_none_or(|saved| !same_chart(saved, chart));
    }

    fn saved(&mut self, path: PathBuf, written: Arc<ChartData>, current: &Arc<ChartData>) {
        self.path = Some(path);
        self.saved_chart = Some(written);
        self.update_dirty(current);
    }

    pub(super) fn project_dir(&self) -> Option<&Path> {
        self.path
            .as_deref()
            .and_then(Path::parent)
            .filter(|p| !p.as_os_str().is_empty())
    }
}

pub fn load_project(path: &Path) -> Result<(Project, Arc<AudioData>)> {
    let project = Project::read(path)?;
    let audio = decode(
        &project.audio,
        &project.chart.metadata.audio_filename.to_ascii_lowercase(),
    )
    .with_context(|| format!("无法解码 {} 中的音频", path.display()))?;
    Ok((project, audio))
}

pub(super) fn import_audio(path: &Path) -> Result<(Project, Arc<AudioData>)> {
    let extension = path
        .extension()
        .and_then(|s| s.to_str())
        .context("音频缺少有效扩展名")?;
    let mut chart = ChartData::default();
    chart.metadata.audio_filename = format!("audio.{extension}");
    if let Some(stem) = path.file_stem() {
        chart.metadata.title = stem.to_string_lossy().into_owned();
    }
    chart.validate()?;
    let encoded = fs::read(path).with_context(|| format!("无法读取音频 {}", path.display()))?;
    let audio = decode(&encoded, &extension.to_ascii_lowercase())
        .with_context(|| format!("无法解码音频 {}", path.display()))?;
    Ok((
        Project {
            chart,
            audio: encoded,
        },
        audio,
    ))
}

// Native save panels confirm overwriting the selected name. If an extension
// changes that destination, the panel has not confirmed replacing this file.
fn save_destination(selected: PathBuf) -> Result<(PathBuf, bool)> {
    if selected
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("arcproj"))
    {
        return Ok((selected, false));
    }
    let destination = selected.with_added_extension("arcproj");
    let confirm = destination
        .try_exists()
        .with_context(|| format!("无法检查保存路径 {}", destination.display()))?;
    Ok((destination, confirm))
}

fn suggested_name(title: &str) -> String {
    let title = title.trim();
    let title = if title.is_empty() { "未命名" } else { title };
    let name = title.replace(
        |c: char| {
            c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        },
        "_",
    );
    format!("{name}.arcproj")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Completed,
    Cancelled,
}

async fn choose_save_path(
    view: &WeakEntity<Editor>,
    cx: &mut AsyncWindowContext,
) -> Result<Option<PathBuf>> {
    let picker = view.update_in(cx, |editor, window, _| {
        let mut picker = AsyncFileDialog::new()
            .set_parent(window)
            .set_title("保存工程")
            .add_filter("街机谱面工程", &["arcproj"]);
        if let Some(path) = &editor.files.path {
            if let Some(dir) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                picker = picker.set_directory(dir);
            }
            if let Some(name) = path.file_name() {
                return picker.set_file_name(name.to_string_lossy());
            }
        }
        picker.set_file_name(suggested_name(&editor.chart.metadata.title))
    })?;
    let Some(file) = picker.save_file().await else {
        return Ok(None);
    };
    let selected = file.path().to_owned();
    let (path, confirm) = cx
        .background_spawn(async move { save_destination(selected) })
        .await?;
    if confirm {
        let answer = cx
            .prompt(
                PromptLevel::Warning,
                "替换已有工程？",
                Some(&path.display().to_string()),
                &[PromptButton::cancel("取消"), PromptButton::new("替换")],
            )
            .await;
        if answer != Ok(1) {
            return Ok(None);
        }
    }
    Ok(Some(path))
}

async fn save_document(
    view: &WeakEntity<Editor>,
    save_as: bool,
    cx: &mut AsyncWindowContext,
) -> Result<Outcome> {
    let current_path = view.read_with(cx, |editor, _| {
        editor.check_audio_end()?;
        anyhow::Ok(editor.files.path.clone())
    })??;
    let path = match current_path {
        Some(path) if !save_as => path,
        _ => match choose_save_path(view, cx).await? {
            Some(path) => path,
            None => return Ok(Outcome::Cancelled),
        },
    };
    // Snapshot after the last dialog. Edits made during I/O are compared to
    // exactly this saved revision, including when continuing a pending close.
    let (written, encoded, duration) = view.read_with(cx, |editor, _| {
        editor.check_audio_end()?;
        anyhow::Ok((
            editor.chart.clone(),
            editor.files.encoded.clone(),
            editor.audio.duration_sec,
        ))
    })??;
    let (path, written) = cx
        .background_spawn(async move {
            Project::write_parts(&path, &written, &encoded, Some(duration))?;
            anyhow::Ok((path, written))
        })
        .await?;
    view.update(cx, |editor, cx| {
        editor.files.saved(path, written, &editor.chart);
        cx.notify();
    })?;
    Ok(Outcome::Completed)
}

// Return the specific revision the user agreed to leave. A discard decision
// changes no state, since a later file picker or decode can still fail.
async fn approve_leave(
    view: &WeakEntity<Editor>,
    cx: &mut AsyncWindowContext,
) -> Result<Option<Arc<ChartData>>> {
    loop {
        let (dirty, chart) =
            view.read_with(cx, |editor, _| (editor.files.dirty, editor.chart.clone()))?;
        if !dirty {
            return Ok(Some(chart));
        }
        let answer = cx
            .prompt(
                PromptLevel::Warning,
                "保存当前工程的更改？",
                Some(&chart.metadata.title),
                &[
                    PromptButton::ok("保存"),
                    PromptButton::new("放弃更改"),
                    PromptButton::cancel("取消"),
                ],
            )
            .await;
        match answer {
            Ok(0) => {
                if save_document(view, false, cx).await? == Outcome::Cancelled {
                    return Ok(None);
                }
            }
            Ok(1) if view.read_with(cx, |editor, _| same_chart(&chart, &editor.chart))? => {
                return Ok(Some(chart));
            }
            Ok(1) => continue,
            _ => return Ok(None),
        }
    }
}

async fn file_transaction(
    cmd: Command,
    view: &WeakEntity<Editor>,
    cx: &mut AsyncWindowContext,
) -> Result<Outcome> {
    if matches!(cmd, Command::Save | Command::SaveAs) {
        return save_document(view, cmd == Command::SaveAs, cx).await;
    }
    let Some(mut approved) = approve_leave(view, cx).await? else {
        return Ok(Outcome::Cancelled);
    };
    if cmd == Command::Close {
        cx.update(|window, _| window.remove_window())?;
        return Ok(Outcome::Completed);
    }
    let picker = cx.update(|window, _| {
        let picker = AsyncFileDialog::new().set_parent(window);
        if cmd == Command::New {
            picker
                .set_title("导入音频并新建工程")
                .add_filter("音频文件", AUDIO_EXTENSIONS)
        } else {
            picker
                .set_title("打开工程")
                .add_filter("街机谱面工程", &["arcproj"])
        }
    })?;
    let Some(file) = picker.pick_file().await else {
        return Ok(Outcome::Cancelled);
    };
    let path = file.path().to_owned();
    loop {
        if !view.read_with(cx, |editor, _| same_chart(&approved, &editor.chart))? {
            let Some(current) = approve_leave(view, cx).await? else {
                return Ok(Outcome::Cancelled);
            };
            approved = current;
        }
        let source = path.clone();
        let (project, audio) = cx
            .background_spawn(async move {
                if cmd == Command::New {
                    import_audio(&source)
                } else {
                    load_project(&source)
                }
            })
            .await?;
        // A pending edit can complete during decoding. Recheck the revision:
        // a subsequent save prompt could also change the file being opened.
        if !view.read_with(cx, |editor, _| same_chart(&approved, &editor.chart))? {
            continue;
        }
        let open_path = (cmd == Command::Open).then_some(path);
        view.update_in(cx, |editor, window, cx| {
            let engine = Engine::new(audio.clone(), &project.chart);
            editor.install_document(project, audio, engine, open_path, window, cx);
        })?;
        return Ok(Outcome::Completed);
    }
}

impl Editor {
    fn check_audio_end(&self) -> Result<()> {
        if let Some(entry) = self.index.past_end(self.audio.duration_sec).next() {
            anyhow::bail!(
                "{}，请先定位修正再保存",
                entry.boundary_message(self.audio.duration_sec)
            );
        }
        Ok(())
    }

    fn install_document(
        &mut self,
        project: Project,
        audio: Arc<AudioData>,
        engine: Engine,
        path: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut next = Self::with_engine(project, audio, engine, window, cx);
        next.copied_notes = std::mem::take(&mut self.copied_notes);
        next.focus = self.focus.clone();
        next.focus.focus(window);
        if let Some(path) = path {
            next.mark_open_path(path);
        } else {
            next.files.saved_chart = None;
            next.files.update_dirty(&next.chart);
        }
        next.files.busy = self.files.busy;
        *self = next;
        cx.notify();
    }

    /// Associate an opened project with its path. Tests can also preset the
    /// first save destination before editing the chart.
    pub fn mark_open_path(&mut self, path: PathBuf) {
        self.files.saved(path, self.chart.clone(), &self.chart);
    }

    pub(super) fn install_close_guard(window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            view.update(cx, |editor, cx| {
                if editor.files.busy || editor.dialog.is_some() {
                    return false;
                }
                if !editor.files.dirty {
                    return true;
                }
                editor.file_command(Command::Close, window, cx);
                false
            })
            .unwrap_or(true)
        });
    }

    pub(super) fn file_command(
        &mut self,
        cmd: Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.files.busy
            || !matches!(
                cmd,
                Command::New | Command::Open | Command::Save | Command::SaveAs | Command::Close
            )
        {
            return;
        }
        self.files.busy = true;
        self.message = None;
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let result = file_transaction(cmd, &view, cx).await;
            let _ = view.update(cx, |editor, cx| {
                editor.files.busy = false;
                if let Err(error) = result {
                    editor.message = Some(format!("{error:#}"));
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{model::Note, ui::register_keys};
    use gpui::{Entity, TestAppContext, VisualTestContext};
    use tempfile::tempdir;

    // Two mono PCM samples at 8 kHz (+0.5, -0.5).
    const WAV: &[u8] = b"RIFF\x28\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data\x04\0\0\0\0\x40\0\xc0";

    #[test]
    fn import_preserves_the_original_extension_and_open_requires_decodable_audio() -> Result<()> {
        let dir = tempdir()?;
        let source = dir.path().join("练习.第二版.WaV");
        fs::write(&source, WAV)?;
        let (mut project, pcm) = import_audio(&source)?;
        assert_eq!(project.chart.metadata.audio_filename, "audio.WaV");
        assert_eq!(project.chart.metadata.title, "练习.第二版");
        assert_eq!(project.audio, WAV);
        assert_eq!(pcm.pcm.len(), 4);
        let saved = dir.path().join("曲谱.arcproj");
        project.save(&saved)?;
        let (reopened, decoded) = load_project(&saved)?;
        assert_eq!(reopened, project);
        assert_eq!(decoded.pcm, pcm.pcm);
        project.audio = b"invalid WAV".to_vec();
        project.save(&saved)?;
        assert!(load_project(&saved).is_err());
        fs::write(&source, &project.audio)?;
        assert!(import_audio(&source).is_err());
        Ok(())
    }

    #[test]
    fn save_as_confirms_the_actual_destination_after_appending_the_extension() -> Result<()> {
        let dir = tempdir()?;
        let selected = dir.path().join("曲谱.v2");
        let target = dir.path().join("曲谱.v2.arcproj");
        assert_eq!(save_destination(selected.clone())?, (target.clone(), false));
        fs::write(&target, b"previous project")?;
        assert_eq!(save_destination(selected)?, (target.clone(), true));
        assert_eq!(fs::read(&target)?, b"previous project");
        let uppercase = dir.path().join("archive.ARCPROJ");
        assert_eq!(save_destination(uppercase.clone())?, (uppercase, false));
        assert_eq!(suggested_name("   "), "未命名.arcproj");
        assert_eq!(suggested_name("作品/第一版"), "作品_第一版.arcproj");
        Ok(())
    }

    #[test]
    fn saved_baseline_tracks_the_written_revision_and_later_undo() {
        let written = Arc::new(ChartData::default());
        let encoded = WAV.to_vec();
        let bytes = encoded.as_ptr();
        let mut files = FileState::new(encoded, written.clone());
        assert_eq!(files.encoded.as_ptr(), bytes);
        let mut edited = (*written).clone();
        edited.notes.push(Note::tap(1, 0, 1920));
        files.saved(
            PathBuf::from("saved.arcproj"),
            written.clone(),
            &Arc::new(edited),
        );
        assert!(files.dirty);
        files.update_dirty(&Arc::new((*written).clone()));
        assert!(!files.dirty);
    }

    fn editor_at(
        cx: &mut TestAppContext,
        path: PathBuf,
    ) -> (Entity<Editor>, &mut VisualTestContext) {
        cx.update(register_keys);
        let project = Project {
            chart: ChartData::default(),
            audio: WAV.to_vec(),
        };
        let pcm = decode(WAV, "wav").unwrap();
        let engine = Engine::without_device(pcm.clone(), &project.chart);
        cx.add_window_view(|window, cx| {
            let mut editor = Editor::with_engine(project, pcm, engine, window, cx);
            editor.mark_open_path(path);
            editor
        })
    }

    fn rename(view: &Entity<Editor>, cx: &mut VisualTestContext, title: &str) {
        cx.update(|_, app| {
            view.update(app, |editor, cx| {
                let mut chart = (*editor.chart).clone();
                chart.metadata.title = title.into();
                assert!(editor.commit_chart(chart, cx));
            })
        });
    }

    #[gpui::test]
    fn legacy_notes_past_eof_are_repairable_before_resaving(cx: &mut TestAppContext) {
        use crate::audio::synth::practice_wav;
        let mut wav = practice_wav();
        wav.truncate(44 + 44100);
        wav[4..8].copy_from_slice(&44136u32.to_le_bytes());
        wav[40..44].copy_from_slice(&44100u32.to_le_bytes());
        let dir = tempdir().unwrap();
        let path = dir.path().join("legacy.arcproj");
        let mut chart = ChartData::default();
        chart
            .notes
            .extend([Note::hold(1, 0, 3072, 1536), Note::tap(2, 1, 4800)]);
        assert!(
            Project::save_parts(&path, &chart, &wav)
                .unwrap_err()
                .to_string()
                .contains("曲尾")
        );
        assert!(!path.exists());
        Project::write_parts(&path, &chart, &wav, None).unwrap();
        let (project, pcm) = load_project(&path).unwrap();
        let engine = Engine::without_device(pcm.clone(), &project.chart);
        cx.update(register_keys);
        let (view, cx) = cx.add_window_view(|w, cx| {
            let mut e = Editor::with_engine(project, pcm, engine, w, cx);
            e.mark_open_path(path.clone());
            e
        });
        cx.simulate_keystrokes("secondary-s");
        cx.run_until_parked();
        assert!(view.read_with(cx, |e, _| e.message.as_ref().unwrap().contains("曲尾")));
        assert_eq!(Project::read(&path).unwrap().chart, chart);
        for id in [1, 2] {
            cx.dispatch_action(Command::RepairEnd);
            assert!(view.read_with(cx, |e, _| e.selected.contains(&id)));
            let r = cx.debug_bounds("dialog-apply").unwrap();
            cx.simulate_click(r.center(), gpui::Modifiers::none());
        }
        cx.simulate_keystrokes("secondary-s");
        cx.run_until_parked();
        let saved = Project::read(&path).unwrap().chart;
        assert_eq!(
            saved.notes,
            [Note::hold(1, 0, 3072, 768), Note::tap(2, 1, 3360)]
        );
        // A tempo edit may put several existing notes past EOF at once. Warn on
        // the main canvas and block the save without losing the last good file.
        cx.update(|_, app| {
            view.update(app, |e, cx| {
                let mut slower = (*e.chart).clone();
                slower.bpm_events[0].bpm = 60.;
                assert!(e.commit_chart(slower, cx));
            })
        });
        assert!(cx.debug_bounds("repair-end").is_some());
        cx.simulate_keystrokes("secondary-s");
        cx.run_until_parked();
        assert_eq!(Project::read(&path).unwrap().chart, saved);
        cx.simulate_keystrokes("secondary-z");
        assert!(view.read_with(cx, |e, _| e.check_audio_end().is_ok()));
        cx.simulate_keystrokes("secondary-z");
        assert!(view.read_with(cx, |e, _| e.check_audio_end().is_err()));
    }

    #[gpui::test]
    fn closing_handles_cancel_failed_save_and_discard(cx: &mut TestAppContext) {
        let dir = tempdir().unwrap();
        let blocked = dir.path().join("blocked.arcproj");
        fs::create_dir(&blocked).unwrap();
        let (view, cx) = editor_at(cx, blocked);
        rename(&view, cx, "保留更改");
        assert!(!cx.simulate_close());
        cx.run_until_parked();
        assert!(cx.has_pending_prompt());
        assert!(!cx.simulate_close());
        cx.simulate_prompt_answer("取消");
        cx.run_until_parked();
        assert!(!cx.has_pending_prompt());
        assert!(view.read_with(cx, |v, _| v.files.dirty
            && !v.files.busy
            && v.message.is_none()));

        cx.simulate_keystrokes("cmd-w");
        cx.simulate_prompt_answer("保存");
        cx.run_until_parked();
        assert!(view.read_with(cx, |v, _| v.files.dirty
            && !v.files.busy
            && v.chart.metadata.title == "保留更改"
            && v.message.as_ref().unwrap().contains("blocked.arcproj")));

        cx.simulate_keystrokes("cmd-q");
        // A pending edit completing after the prompt has opened has its own revision.
        rename(&view, cx, "更新的更改");
        cx.simulate_prompt_answer("放弃更改");
        cx.run_until_parked();
        assert!(cx.has_pending_prompt());
        cx.simulate_prompt_answer("放弃更改");
        cx.run_until_parked();
        assert!(cx.read(|app| app.windows().is_empty()));
    }

    #[gpui::test]
    fn first_save_replaces_an_empty_file_at_the_preset_path(cx: &mut TestAppContext) {
        let dir = tempdir().unwrap();
        let source = dir.path().join("音轨.WAV");
        let destination = dir.path().join("首次保存.arcproj");
        fs::write(&source, WAV).unwrap();
        fs::write(&destination, []).unwrap();
        let (project, pcm) = import_audio(&source).unwrap();
        assert!(project.chart.notes.is_empty());
        let engine = Engine::without_device(pcm.clone(), &project.chart);
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut editor = Editor::with_engine(project, pcm, engine, window, cx);
            editor.mark_open_path(destination.clone());
            editor
        });
        // This fixture contains only two sample frames.
        let note = Note::tap(1, 2, 0);
        cx.update(|_, app| {
            view.update(app, |editor, cx| {
                let mut chart = (*editor.chart).clone();
                chart.notes.push(note);
                assert!(editor.commit_chart(chart, cx) && editor.files.dirty);
            })
        });
        cx.dispatch_action(Command::Save);
        cx.run_until_parked();
        assert!(!cx.has_pending_prompt());
        assert!(view.read_with(cx, |editor, _| !editor.files.busy && !editor.files.dirty));
        let (saved, _) = load_project(&destination).unwrap();
        assert_eq!(saved.chart.notes, [note]);
        assert_eq!(saved.audio, WAV);
    }

    #[gpui::test]
    fn close_after_saving_uses_the_current_path_and_latest_chart(cx: &mut TestAppContext) {
        let dir = tempdir().unwrap();
        let path = dir.path().join("saved.arcproj");
        let (view, cx) = editor_at(cx, path.clone());
        rename(&view, cx, "第一版");
        cx.dispatch_action(Command::Close);
        rename(&view, cx, "保存这一版");
        cx.simulate_prompt_answer("保存");
        cx.run_until_parked();
        assert!(cx.read(|app| app.windows().is_empty()));
        let (reopened, _) = load_project(&path).unwrap();
        assert_eq!(reopened.chart.metadata.title, "保存这一版");
        assert_eq!(reopened.audio, WAV);
    }

    #[gpui::test]
    fn installing_an_import_keeps_focus_and_resets_document_state(cx: &mut TestAppContext) {
        let dir = tempdir().unwrap();
        let (view, cx) = editor_at(cx, dir.path().join("old.arcproj"));
        rename(&view, cx, "旧谱面");
        let source = dir.path().join("新的录音.WAV");
        fs::write(&source, WAV).unwrap();
        let (project, pcm) = import_audio(&source).unwrap();
        let engine = Engine::without_device(pcm.clone(), &project.chart);
        cx.update(|window, app| {
            view.update(app, |v, cx| {
                let focus = v.focus.clone();
                v.selected.insert(99);
                v.engine.seek(v.audio.duration_sec);
                assert!(v.history.can_undo());
                let bytes = project.audio.as_ptr();
                v.install_document(project, pcm.clone(), engine, None, window, cx);
                assert!(v.focus == focus && focus.is_focused(window));
                assert!(v.selected.is_empty() && !v.history.can_undo());
                assert!(Arc::ptr_eq(&v.audio, &pcm));
                assert_eq!(v.engine.time(), 0.0);
                assert_eq!(v.index.taps + v.index.holds, 0);
                assert_eq!(v.chart.metadata.title, "新的录音");
                assert_eq!(v.files.encoded.as_ptr(), bytes);
                assert!(v.files.path.is_none() && v.files.dirty);
                v.files.update_dirty(&v.chart);
                assert!(v.files.dirty);
            })
        });
    }
}
