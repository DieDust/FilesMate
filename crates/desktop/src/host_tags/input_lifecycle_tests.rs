//! Source-only regressions. NOT COMPILED OR RUN in the E source phase.
//! Pure tests use production helpers/keymap/TextBuffer, not a Python model.
//! They do not establish actual Window focus, native IME or clipboard transport.
use ::core::prelude::v1::test;
use super::*;

// Compile the identical production editing source used by Input::key. This is
// not a replacement cursor implementation; the source identity is frozen.
#[path = "../input_edit.rs"]
mod editing;

#[test]
fn definition_selection_replaces_the_whole_name_on_the_first_commit() {
    let mut buffer = definition_buffer("old\u{4e2d}\u{1f600}".into());
    assert_eq!(buffer.selection, 0..buffer.text.len());
    assert_eq!(buffer.anchor, 0);
    assert!(buffer.marked.is_none());
    assert!(buffer.composition_original.is_none());
    buffer.replace(None, "n", false, None);
    assert_eq!(buffer.text, "n");
    buffer.replace(None, "i", false, None);
    assert_eq!(buffer.text, "ni");
    assert_eq!(buffer.selection, 2..2);
}

#[test]
fn fresh_definition_buffer_supports_ime_commit_and_cancel_without_old_ranges() {
    let mut buffer = definition_buffer("old name".into());
    buffer.replace(None, "ni", true, None);
    assert_eq!(buffer.marked, Some(0..2));
    assert!(buffer.cancel_composition());
    assert_eq!(buffer.text, "old name");
    assert_eq!(buffer.selection, 0..8);
    buffer.replace(None, "ni", true, None);
    buffer.replace(None, "\u{4f60}", false, None);
    assert_eq!(buffer.text, "\u{4f60}");
    assert!(buffer.marked.is_none());
    assert!(buffer.composition_original.is_none());
    let fresh = definition_buffer(String::new());
    assert!(fresh.text.is_empty());
    assert_eq!(fresh.selection, 0..0);
    assert_eq!(fresh.anchor, 0);
    assert!(fresh.marked.is_none());
    assert!(fresh.composition_original.is_none());
}

#[test]
fn only_the_active_editor_can_submit_or_notify_after_replacement_or_close() {
    for mode in [Mode::Manage, Mode::Selection, Mode::Results(Scope::Tag(7))] {
        assert!(active_input_event(mode, Some(12), 12));
        assert!(!active_input_event(mode, Some(13), 12));
        assert!(!active_input_event(mode, None, 12));
    }
    assert!(!active_input_event(Mode::Closed, Some(12), 12));
    // Replacement can occur without a Mode change. Never accept by Mode alone.
    assert!(!active_input_event(Mode::Selection, Some(22), 21));
}

#[test]
fn dismiss_invalidates_editor_focus_request_capture_and_pending_ui_receipt() {
    let mut state = State::default();
    state.mode = Mode::Selection;
    let current = menu::Context { binding: menu::Binding { owner: 7,
        ticket: Ticket { session: 4, lane: Lane::Directory, generation: 1 },
        revision: 2, query_generation: 0, selection_epoch: 3, menu_generation: 4 },
        selected: 1, selected_directories: 0, selected_unavailable: false,
        selection_pending: false, destination_ready: true, clipboard_available: false,
        mutation_blocked: false };
    state.capture = Some(Capture { model: menu::MenuModel::new(current,
        fm_contracts::context_menu::ThirdPartyMode::MoreOptions,
        menu::ShellBridge::default(), menu::ShellShape::NotQueried).with_tag_editor(),
        context: current, files: vec![LocatedFile { id: FileId { volume: 1, object: 2 },
            path: PathBuf::from("C:\\private-fixture\\old.txt") }] });
    state.pending_capture = true;
    state.focus_pending = true;
    state.page_session = Some(4);
    state.page_directory = Some(PathBuf::from("C:\\private-fixture"));
    state.search_pending = true;
    state.search_needed = true;
    state.mutation = Some("assignment");
    let epoch = state.epoch;
    assert!(state.dismiss().is_none());
    assert_eq!(state.mode, Mode::Closed);
    assert!(state.capture.is_none());
    assert!(!state.pending_capture);
    assert!(!state.focus_pending);
    assert!(state.input.is_none());
    assert!(state.page_session.is_none());
    assert!(state.page_directory.is_none());
    assert!(!state.search_pending);
    assert!(!state.search_needed);
    assert!(state.mutation.is_none());
    assert_ne!(state.epoch, epoch);
    assert!(!active_input_event(state.mode, None, 21));
    // Browser still calls Input::retire and requests actual pane focus outside
    // this pure seam. No assertion here claims those native effects occurred.
}

#[test]
fn selection_card_keeps_all_fifteen_file_bindings_out_of_text_and_button_paths() {
    let keymap = gpui::Keymap::new(keyboard::file_bindings());
    let keys = ["alt-enter", "ctrl-alt-o", "ctrl-alt-e", "ctrl-alt-c", "f5",
        "ctrl-shift-c", "ctrl-shift-m", "ctrl-c", "ctrl-x", "ctrl-v", "f2",
        "delete", "ctrl-shift-n", "ctrl-z", "ctrl-y"];
    for leaf in ["TextInput", "Button", "Browser"] {
        let context = [gpui::KeyContext::parse(keyboard::root_context(true)).unwrap(),
            gpui::KeyContext::parse("TagPage TagSelectionCard").unwrap(),
            gpui::KeyContext::parse(leaf).unwrap()];
        for key in keys {
            let (bindings, pending) = keymap.bindings_for_input(
                &[gpui::Keystroke::parse(key).unwrap()], &context);
            assert!(bindings.is_empty(), "file binding escaped card: {key}");
            assert!(!pending);
        }
    }
    let normal = [gpui::KeyContext::parse(keyboard::root_context(false)).unwrap()];
    for key in keys {
        let (bindings, pending) = keymap.bindings_for_input(
            &[gpui::Keystroke::parse(key).unwrap()], &normal);
        assert_eq!(bindings.len(), 1, "normal binding changed: {key}");
        assert!(!pending);
    }
    let text = [normal[0].clone(), gpui::KeyContext::parse("TextInput").unwrap()];
    assert!(keymap.bindings_for_input(&[gpui::Keystroke::parse("ctrl-c").unwrap()], &text).0.is_empty());
    // This is the real matcher, not Window dispatch, action capture, or OS copy.
}

#[test]
fn selected_text_copy_and_paste_preserve_partial_unicode_and_empty_no_write_case() {
    let mut buffer = definition_buffer("left-mid-right".into());
    let (selection, anchor) = editing::move_cursor(&buffer.text, &buffer.selection,
        buffer.anchor, "home", false).unwrap();
    buffer.selection = selection; buffer.anchor = anchor;
    for _ in 0..4 {
        let (selection, anchor) = editing::move_cursor(&buffer.text, &buffer.selection,
            buffer.anchor, "right", true).unwrap();
        buffer.selection = selection; buffer.anchor = anchor;
    }
    assert_eq!(editing::selected_text(&buffer.text, &buffer.selection).as_deref(), Some("left"));
    buffer.selection = 0..0;
    assert_eq!(editing::selected_text(&buffer.text, &buffer.selection), None);
    let mut unicode = definition_buffer("a\u{4e2d}\u{1f600}b".into());
    unicode.selection = 1..8;
    let selected = editing::selected_text(&unicode.text, &unicode.selection).unwrap();
    assert_eq!(selected, "\u{4e2d}\u{1f600}");
    unicode.replace(None, "", false, None);
    assert_eq!(unicode.text, "ab");
    unicode.replace(None, &editing::paste_text(&selected), false, None);
    assert_eq!(unicode.text, "a\u{4e2d}\u{1f600}b");
    assert_eq!(editing::selected_text(&unicode.text, &(2..3)), None);
}

#[cfg(windows)]
mod platform_workflow {
    use ::core::prelude::v1::test;
    use super::*;
    use fm_contracts::context_menu::ThirdPartyMode;
    use std::{fs, path::Path, time::{Duration, Instant}};

    // All functions below are reachable only from ignored tests. A later run
    // requires separate authorization and an explicitly supplied PRIVATE parent.
    // Never fall back to the real profile, temp directory or arbitrary clipboard.
    fn fixture(label: &str) -> PathBuf {
        assert_eq!(std::env::var("FILESMATE_INPUT_LIFECYCLE_TEST_AUTHORIZED").as_deref(), Ok("1"));
        let parent = PathBuf::from(std::env::var_os("FILESMATE_INPUT_LIFECYCLE_TEST_ROOT")
            .expect("explicit private fixture parent required"));
        assert!(parent.is_absolute() && parent.is_dir());
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root = parent.join(format!("input-lifecycle-{label}-{}-{unique}", std::process::id()));
        fs::create_dir(&root).expect("create new private fixture only; never reuse history");
        root
    }
    fn context(generation: u64) -> workflow::Context {
        workflow::Context { command: commands::Context { owner: 7,
            ticket: Ticket { session: 11, lane: Lane::Directory, generation },
            view_revision: 4, selection_epoch: generation }, query_generation: generation }
    }
    fn menu_context(ctx: workflow::Context) -> menu::Context {
        menu::Context { binding: menu::Binding { owner: ctx.command.owner, ticket: ctx.command.ticket,
            revision: ctx.command.view_revision, query_generation: ctx.query_generation,
            selection_epoch: ctx.command.selection_epoch, menu_generation: 8 }, selected: 1,
            selected_directories: 0, selected_unavailable: false, selection_pending: false,
            destination_ready: true, clipboard_available: false, mutation_blocked: false }
    }
    fn capture(c: &mut workflow::Controller, ctx: workflow::Context, file: LocatedFile) -> Result<(), String> {
        let current = menu_context(ctx);
        let model = menu::MenuModel::new(current, ThirdPartyMode::MoreOptions,
            menu::ShellBridge::default(), menu::ShellShape::NotQueried).with_tag_editor();
        c.capture_selection(&model, current, vec![file])
    }
    fn settle(c: &mut workflow::Controller, ctx: workflow::Context) -> Result<(), String> {
        let until = Instant::now() + Duration::from_secs(8);
        while c.busy() {
            c.poll(Some(ctx))?;
            assert!(Instant::now() < until, "private workflow completion deadline");
            std::thread::yield_now();
        }
        Ok(())
    }
    fn start(root: &Path, ctx: workflow::Context) -> workflow::Controller {
        let mut c = workflow::Controller::start(root.join("profile")).unwrap();
        c.bind(Some(ctx)).unwrap(); c.refresh().unwrap(); settle(&mut c, ctx).unwrap(); c
    }
    fn file(root: &Path, name: &str) -> LocatedFile {
        let path = root.join(name);
        use std::io::Write;
        let mut f = fs::OpenOptions::new().write(true).create_new(true).open(&path).unwrap();
        f.write_all(b"owned E fixture").unwrap(); drop(f);
        fm_platform_windows::inspect(&path).unwrap().file
    }
    fn create(c: &mut workflow::Controller, ctx: workflow::Context) -> i64 {
        c.edit_catalog(commands::Command::Create { name: "E fixture".into(), color: 0x50ae91 }).unwrap();
        settle(c, ctx).unwrap(); c.catalog().unwrap().tags[0].id
    }

    #[test]
    #[ignore = "separate native/config/file-fixture authorization and explicit private root required"]
    fn switch_drops_old_projection_and_loads_only_the_new_file_identity() {
        let root = fixture("switch"); let first = file(&root, "first.txt"); let second = file(&root, "second.txt");
        let old = context(1); let new = context(2); let mut c = start(&root, old);
        let tag = create(&mut c, old);
        capture(&mut c, old, first.clone()).unwrap(); settle(&mut c, old).unwrap();
        c.assign(vec![tag], metadata::Assignment::Add).unwrap(); settle(&mut c, old).unwrap();
        capture(&mut c, old, first.clone()).unwrap(); // pending old projection
        c.bind(Some(new)).unwrap();
        assert!(c.selection().is_none()); assert!(c.catalog().is_none());
        assert!(!c.poll(Some(new)).unwrap());
        c.refresh().unwrap(); settle(&mut c, new).unwrap();
        assert!(capture(&mut c, old, first.clone()).is_err()); // stale binding
        capture(&mut c, new, second.clone()).unwrap(); settle(&mut c, new).unwrap();
        assert_eq!(c.selection().unwrap().files, vec![second.clone()]);
        assert_eq!(c.selection().unwrap().assigned_count(tag), 0);
        assert_eq!(fs::read(first.path).unwrap(), b"owned E fixture");
        assert_eq!(fs::read(second.path).unwrap(), b"owned E fixture");
    }

    #[test]
    #[ignore = "separate native/config/file-fixture authorization and explicit private root required"]
    fn close_discards_pending_ui_reply_without_undoing_a_committed_definition() {
        let root = fixture("close"); let selected = file(&root, "selected.txt");
        let ctx = context(1); let mut c = start(&root, ctx); let tag = create(&mut c, ctx);
        capture(&mut c, ctx, selected).unwrap(); // pending read, not an uncommitted write
        c.bind(None).unwrap(); assert!(!c.poll(None).unwrap());
        assert!(c.selection().is_none()); assert!(c.catalog().is_none());
        c.bind(Some(context(2))).unwrap(); c.refresh().unwrap(); settle(&mut c, context(2)).unwrap();
        assert!(c.catalog().unwrap().tags.iter().any(|t| t.id == tag));
    }

    #[test]
    #[ignore = "separate native/config/file-fixture authorization and explicit private root required"]
    fn validation_error_clears_projection_and_explicit_refresh_recovers() {
        let root = fixture("error"); let selected = file(&root, "selected.txt");
        let ctx = context(1); let mut c = start(&root, ctx); create(&mut c, ctx);
        capture(&mut c, ctx, selected.clone()).unwrap(); settle(&mut c, ctx).unwrap();
        c.edit_catalog(commands::Command::Create { name: String::new(), color: 0x50ae91 }).unwrap();
        assert!(settle(&mut c, ctx).is_err());
        assert!(c.error().is_some()); assert!(c.catalog().is_none()); assert!(c.selection().is_none());
        c.refresh().unwrap(); settle(&mut c, ctx).unwrap();
        capture(&mut c, ctx, selected).unwrap(); settle(&mut c, ctx).unwrap();
        assert!(c.error().is_none()); assert_eq!(c.selection().unwrap().files.len(), 1);
    }
}
