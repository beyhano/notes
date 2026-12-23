//! Application actions and key bindings.

use std::rc::Rc;

use gpui::{Action, App, KeyBinding, KeyBindingContextPredicate, actions};

use crate::editor::{
    Backspace, Copy, Cut, Delete, Down, End, Enter, FormatBold, FormatItalic, FormatLink, Home,
    Left, Paste, Redo, Right, SelectAll, SelectDown, SelectLeft, SelectRight, SelectUp, Tab, Undo,
    Up,
};

actions!(
    notes,
    [
        Save,
        NewFile,
        CloseTab,
        NextTab,
        PrevTab,
        ToggleSidebar,
        TogglePreview,
        ToggleTheme,
        OpenFolder,
        SubmitPrompt,
        CancelPrompt,
        OpenPalette,
        FocusSearch,
        PaletteUp,
        PaletteDown,
        CloseContextMenu,
    ]
);

fn load_binding<A: Action>(
    keystrokes: &str,
    action: A,
    context: Option<&str>,
    cx: &App,
) -> Option<KeyBinding> {
    let predicate = match context {
        Some(source) => Some(Rc::new(KeyBindingContextPredicate::parse(source).ok()?)),
        None => None,
    };
    KeyBinding::load(keystrokes, Box::new(action), predicate, false, None, cx).ok()
}

/// Registers all application shortcuts.
///
/// Uses the `secondary-` modifier prefix, which resolves to Cmd on macOS and
/// Ctrl on Linux/Windows via `KeyBinding::load`.
pub fn bind_keys(cx: &mut App) {
    let mut bindings: Vec<KeyBinding> = Vec::new();

    // Application-level actions remain global so they bubble from the editor
    // and prompt input up to the AppShell root handlers. ToggleSidebar is
    // scoped to non-editor contexts so secondary-b can format bold in editors.
    bindings.extend(
        [
            load_binding("secondary-s", Save, None, cx),
            load_binding("secondary-n", NewFile, None, cx),
            load_binding("secondary-w", CloseTab, None, cx),
            load_binding("secondary-tab", NextTab, None, cx),
            load_binding("secondary-shift-tab", PrevTab, None, cx),
            load_binding("secondary-b", ToggleSidebar, Some("Notes && !Editor"), cx),
            load_binding("secondary-e", TogglePreview, None, cx),
            load_binding("secondary-shift-t", ToggleTheme, None, cx),
            load_binding("secondary-o", OpenFolder, None, cx),
            load_binding("secondary-p", OpenPalette, None, cx),
            load_binding("secondary-shift-f", FocusSearch, None, cx),
        ]
        .into_iter()
        .flatten(),
    );

    // Escape closes an open context menu unless a focused prompt/input handles
    // it first (scoped PromptInput bindings take precedence).
    bindings.extend(
        [load_binding("escape", CloseContextMenu, None, cx)]
            .into_iter()
            .flatten(),
    );

    // Command palette navigation, scoped to the palette key context.
    bindings.extend(
        [
            load_binding("up", PaletteUp, Some("Palette"), cx),
            load_binding("down", PaletteDown, Some("Palette"), cx),
        ]
        .into_iter()
        .flatten(),
    );

    // Multiline editor actions, scoped to the editor's key context.
    bindings.extend(
        [
            load_binding("left", Left, Some("Editor"), cx),
            load_binding("right", Right, Some("Editor"), cx),
            load_binding("up", Up, Some("Editor"), cx),
            load_binding("down", Down, Some("Editor"), cx),
            load_binding("home", Home, Some("Editor"), cx),
            load_binding("end", End, Some("Editor"), cx),
            load_binding("shift-left", SelectLeft, Some("Editor"), cx),
            load_binding("shift-right", SelectRight, Some("Editor"), cx),
            load_binding("shift-up", SelectUp, Some("Editor"), cx),
            load_binding("shift-down", SelectDown, Some("Editor"), cx),
            load_binding("secondary-a", SelectAll, Some("Editor"), cx),
            load_binding("backspace", Backspace, Some("Editor"), cx),
            load_binding("delete", Delete, Some("Editor"), cx),
            load_binding("enter", Enter, Some("Editor"), cx),
            load_binding("tab", Tab, Some("Editor"), cx),
            load_binding("secondary-v", Paste, Some("Editor"), cx),
            load_binding("secondary-c", Copy, Some("Editor"), cx),
            load_binding("secondary-x", Cut, Some("Editor"), cx),
            load_binding("secondary-z", Undo, Some("Editor"), cx),
            load_binding("secondary-shift-z", Redo, Some("Editor"), cx),
            load_binding("secondary-b", FormatBold, Some("Editor"), cx),
            load_binding("secondary-i", FormatItalic, Some("Editor"), cx),
            load_binding("secondary-k", FormatLink, Some("Editor"), cx),
        ]
        .into_iter()
        .flatten(),
    );

    // Single-line prompt input actions, scoped to the prompt key context.
    bindings.extend(
        [
            load_binding("left", Left, Some("PromptInput"), cx),
            load_binding("right", Right, Some("PromptInput"), cx),
            load_binding("home", Home, Some("PromptInput"), cx),
            load_binding("end", End, Some("PromptInput"), cx),
            load_binding("backspace", Backspace, Some("PromptInput"), cx),
            load_binding("delete", Delete, Some("PromptInput"), cx),
            load_binding("secondary-a", SelectAll, Some("PromptInput"), cx),
            load_binding("secondary-v", Paste, Some("PromptInput"), cx),
            load_binding("secondary-c", Copy, Some("PromptInput"), cx),
            load_binding("secondary-x", Cut, Some("PromptInput"), cx),
            load_binding("enter", SubmitPrompt, Some("PromptInput"), cx),
            load_binding("escape", CancelPrompt, Some("PromptInput"), cx),
        ]
        .into_iter()
        .flatten(),
    );

    cx.bind_keys(bindings);
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Action, OperatingSystem};

    #[test]
    fn shortcut_list_is_complete() {
        let shortcuts = [
            ("secondary-s", Save::name_for_type()),
            ("secondary-n", NewFile::name_for_type()),
            ("secondary-w", CloseTab::name_for_type()),
            ("secondary-tab", NextTab::name_for_type()),
            ("secondary-shift-tab", PrevTab::name_for_type()),
            ("secondary-b", ToggleSidebar::name_for_type()),
            ("secondary-e", TogglePreview::name_for_type()),
            ("secondary-shift-t", ToggleTheme::name_for_type()),
            ("secondary-o", OpenFolder::name_for_type()),
            ("secondary-p", OpenPalette::name_for_type()),
            ("secondary-shift-f", FocusSearch::name_for_type()),
        ];
        assert_eq!(shortcuts.len(), 11);
        assert_eq!(Save::name_for_type(), "notes::Save");
        assert_eq!(SubmitPrompt::name_for_type(), "notes::SubmitPrompt");
        assert!(
            shortcuts
                .iter()
                .all(|(keystroke, _)| keystroke.starts_with("secondary-"))
        );
        assert!(
            shortcuts
                .iter()
                .all(|(_, action)| action.starts_with("notes::"))
        );
    }

    #[test]
    fn editor_and_prompt_actions_are_scoped() {
        let predicate = KeyBindingContextPredicate::parse("Editor").unwrap();
        let context_stack = [gpui::KeyContext::parse("Notes Editor").unwrap()];
        assert!(predicate.depth_of(&context_stack).is_some());

        let prompt_predicate = KeyBindingContextPredicate::parse("PromptInput").unwrap();
        let prompt_stack = [gpui::KeyContext::parse("Notes PromptInput").unwrap()];
        assert!(prompt_predicate.depth_of(&prompt_stack).is_some());
        assert_eq!(predicate.depth_of(&prompt_stack), None);

        assert_eq!(Left::name_for_type(), "editor::Left");
        assert_eq!(Enter::name_for_type(), "editor::Enter");
        assert_eq!(Undo::name_for_type(), "editor::Undo");
        assert_eq!(PaletteUp::name_for_type(), "notes::PaletteUp");
        assert_eq!(PaletteDown::name_for_type(), "notes::PaletteDown");
        assert_eq!(OpenPalette::name_for_type(), "notes::OpenPalette");
        assert_eq!(FocusSearch::name_for_type(), "notes::FocusSearch");

        let palette_predicate = KeyBindingContextPredicate::parse("Palette").unwrap();
        let palette_stack = [
            gpui::KeyContext::parse("Notes").unwrap(),
            gpui::KeyContext::parse("Palette").unwrap(),
            gpui::KeyContext::parse("PromptInput").unwrap(),
        ];
        assert!(palette_predicate.depth_of(&palette_stack).is_some());
    }

    #[test]
    fn formatting_shortcuts_win_in_editor_and_sidebar_wins_outside() {
        let format_predicate = KeyBindingContextPredicate::parse("Editor").unwrap();
        let sidebar_predicate = KeyBindingContextPredicate::parse("Notes && !Editor").unwrap();
        let editor_stack = [
            gpui::KeyContext::parse("Notes").unwrap(),
            gpui::KeyContext::parse("Editor").unwrap(),
        ];
        assert!(format_predicate.depth_of(&editor_stack).is_some());
        assert_eq!(sidebar_predicate.depth_of(&editor_stack), None);

        let app_stack = [gpui::KeyContext::parse("Notes").unwrap()];
        assert_eq!(format_predicate.depth_of(&app_stack), None);
        assert!(sidebar_predicate.depth_of(&app_stack).is_some());

        let palette_stack = [
            gpui::KeyContext::parse("Notes").unwrap(),
            gpui::KeyContext::parse("Palette").unwrap(),
            gpui::KeyContext::parse("PromptInput").unwrap(),
        ];
        assert_eq!(format_predicate.depth_of(&palette_stack), None);
        assert!(sidebar_predicate.depth_of(&palette_stack).is_some());

        assert_eq!(FormatBold::name_for_type(), "editor::FormatBold");
        assert_eq!(FormatItalic::name_for_type(), "editor::FormatItalic");
        assert_eq!(FormatLink::name_for_type(), "editor::FormatLink");
    }

    #[test]
    fn prompt_cancel_escape_is_scoped_above_global_close_context_menu() {
        assert_eq!(CloseContextMenu::name_for_type(), "notes::CloseContextMenu");
        assert_eq!(CancelPrompt::name_for_type(), "notes::CancelPrompt");

        let prompt_cancel = KeyBindingContextPredicate::parse("PromptInput").unwrap();
        let prompt_stack = [
            gpui::KeyContext::parse("Notes").unwrap(),
            gpui::KeyContext::parse("PromptInput").unwrap(),
        ];
        assert_eq!(prompt_cancel.depth_of(&prompt_stack), Some(2));
        let app_stack = [gpui::KeyContext::parse("Notes").unwrap()];
        assert_eq!(prompt_cancel.depth_of(&app_stack), None);

        let keymap = gpui::Keymap::new(vec![
            gpui::KeyBinding::new("escape", CloseContextMenu, None),
            gpui::KeyBinding::new("escape", CancelPrompt, Some("PromptInput")),
        ]);
        let escape = gpui::Keystroke::parse("escape").unwrap();
        let (prompt_bindings, _) =
            keymap.bindings_for_input(std::slice::from_ref(&escape), &prompt_stack);
        assert_eq!(prompt_bindings[0].action().name(), "notes::CancelPrompt");
        let (app_bindings, _) =
            keymap.bindings_for_input(std::slice::from_ref(&escape), &app_stack);
        assert_eq!(app_bindings.len(), 1);
        assert_eq!(app_bindings[0].action().name(), "notes::CloseContextMenu");
    }

    #[test]
    fn secondary_maps_to_command_on_mac_and_control_elsewhere() {
        let mac = gpui::Keystroke::parse_with_os("secondary-s", OperatingSystem::Mac).unwrap();
        assert!(mac.modifiers.platform);
        assert!(!mac.modifiers.control);

        let linux = gpui::Keystroke::parse_with_os("secondary-s", OperatingSystem::Linux).unwrap();
        assert!(linux.modifiers.control);
        assert!(!linux.modifiers.platform);
    }
}
