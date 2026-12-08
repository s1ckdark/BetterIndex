use crate::ipc_client::DaemonClient;
use crate::l10n::{
    L10n, TierFilter, UiSearchMode, format_bytes, shorten_home, tier_label, tier_short_badge,
};
use crate::ui_prefs::AppLanguage;
use betterindex::actions;
use betterindex::models::{ChangeEvent, ChangeKind, IndexStatus, IndexTier, SearchHit};
use gtk4::gdk;
use gtk4::gio;
use gtk4::glib;
use gtk4::pango;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone)]
pub struct LauncherWindow {
    pub window: adw::Window,
    inner: Rc<LauncherInner>,
}

struct LauncherInner {
    window: adw::Window,
    toast_overlay: adw::ToastOverlay,
    client: DaemonClient,

    // Header
    search_icon: gtk4::Image,
    search_entry: gtk4::Entry,
    clear_btn: gtk4::Button,
    latency_label: gtk4::Label,
    settings_btn: gtk4::Button,

    // Mode & Tier bar
    mode_buttons: [(UiSearchMode, gtk4::Button); 4],
    tier_buttons: [(TierFilter, gtk4::Button); 4],
    status_dot: gtk4::Box,
    status_label: gtk4::Label,

    // Body: left list stack & right inspector
    list_stack: gtk4::Stack,
    results_list: gtk4::ListBox,
    empty_label: gtk4::Label,
    offline_title: gtk4::Label,
    offline_err: gtk4::Label,
    reconnect_btn: gtk4::Button,

    inspector_stack: gtk4::Stack,
    inspector_empty_label: gtk4::Label,
    inspector_icon: gtk4::Image,
    inspector_name: gtk4::Label,
    inspector_parent: gtk4::Label,
    btn_open: gtk4::Button,
    btn_files: gtk4::Button,
    btn_copy: gtk4::Button,
    btn_terminal: gtk4::Button,
    meta_box: gtk4::Box,
    preview_header: gtk4::Label,
    preview_scroll: gtk4::ScrolledWindow,
    preview_view: gtk4::TextView,

    // Footer hints
    hint_open: gtk4::Label,
    hint_files: gtk4::Label,
    hint_copy: gtk4::Label,
    hint_terminal: gtk4::Label,
    hint_mode: gtk4::Label,
    hint_close: gtk4::Label,

    // Dynamic state
    lang: Cell<AppLanguage>,
    mode: Cell<UiSearchMode>,
    tier_filter: Cell<TierFilter>,
    daemon_connected: Cell<bool>,
    selected_index: Cell<usize>,
    hits: RefCell<Vec<SearchHit>>,
    recent_events: RefCell<Vec<ChangeEvent>>,
    status: RefCell<Option<IndexStatus>>,
    search_seq: Arc<AtomicU64>,
    preview_seq: Arc<AtomicU64>,
    debounce_source: RefCell<Option<glib::SourceId>>,
    on_open_settings: Rc<dyn Fn()>,
}

impl LauncherWindow {
    pub fn new(
        app: &adw::Application,
        client: DaemonClient,
        lang: AppLanguage,
        on_open_settings: Rc<dyn Fn()>,
    ) -> Self {
        let l10n = L10n::from_pref(lang);

        let window = adw::Window::builder()
            .application(app)
            .title("BetterIndex")
            .default_width(780)
            .default_height(520)
            .resizable(true)
            .decorated(false)
            .hide_on_close(true)
            .build();
        window.add_css_class("bi-launcher-window");

        let toast_overlay = adw::ToastOverlay::new();
        let root_card = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        root_card.add_css_class("bi-launcher-card");
        toast_overlay.set_child(Some(&root_card));
        window.set_content(Some(&toast_overlay));

        // 1. Search Header (also acts as WindowHandle so users can drag the frameless panel)
        let header_handle = gtk4::WindowHandle::new();
        let header_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
        header_box.add_css_class("bi-search-header");
        header_box.set_margin_start(16);
        header_box.set_margin_end(14);
        header_box.set_margin_top(12);
        header_box.set_margin_bottom(12);

        let search_icon = gtk4::Image::from_icon_name("system-search-symbolic");
        search_icon.set_pixel_size(20);
        search_icon.add_css_class("dim-label");

        let search_entry = gtk4::Entry::new();
        search_entry.set_hexpand(true);
        search_entry.set_has_frame(false);
        search_entry.set_placeholder_text(Some(l10n.search_placeholder()));
        search_entry.add_css_class("bi-search-entry");

        let clear_btn = gtk4::Button::from_icon_name("edit-clear-symbolic");
        clear_btn.add_css_class("flat");
        clear_btn.add_css_class("circular");
        clear_btn.set_visible(false);
        clear_btn.set_can_focus(false);

        let latency_label = gtk4::Label::new(None);
        latency_label.add_css_class("bi-latency-pill");
        latency_label.set_visible(false);

        let settings_btn = gtk4::Button::from_icon_name("emblem-system-symbolic");
        settings_btn.add_css_class("flat");
        settings_btn.add_css_class("circular");
        settings_btn.set_can_focus(false);
        settings_btn.set_tooltip_text(Some(l10n.settings_window_title()));

        header_box.append(&search_icon);
        header_box.append(&search_entry);
        header_box.append(&clear_btn);
        header_box.append(&latency_label);
        header_box.append(&settings_btn);
        header_handle.set_child(Some(&header_box));
        root_card.append(&header_handle);

        root_card.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));

        // 2. Mode & Tier Filter Bar
        let mode_bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
        mode_bar.add_css_class("bi-mode-bar");
        mode_bar.set_margin_start(14);
        mode_bar.set_margin_end(14);
        mode_bar.set_margin_top(6);
        mode_bar.set_margin_bottom(6);

        let make_pill = |label: &str| {
            let btn = gtk4::Button::with_label(label);
            btn.add_css_class("flat");
            btn.add_css_class("bi-pill");
            btn.set_can_focus(false);
            btn
        };

        let mode_buttons = [
            (
                UiSearchMode::All,
                make_pill(l10n.search_mode_label(UiSearchMode::All)),
            ),
            (
                UiSearchMode::Name,
                make_pill(l10n.search_mode_label(UiSearchMode::Name)),
            ),
            (
                UiSearchMode::Content,
                make_pill(l10n.search_mode_label(UiSearchMode::Content)),
            ),
            (
                UiSearchMode::Recent,
                make_pill(l10n.search_mode_label(UiSearchMode::Recent)),
            ),
        ];
        for (_, btn) in &mode_buttons {
            mode_bar.append(btn);
        }

        let bar_sep = gtk4::Separator::new(gtk4::Orientation::Vertical);
        bar_sep.set_margin_start(4);
        bar_sep.set_margin_end(4);
        mode_bar.append(&bar_sep);

        let tier_buttons = [
            (TierFilter::All, make_pill(l10n.all_label())),
            (TierFilter::Hot, make_pill("Hot")),
            (TierFilter::Warm, make_pill("Warm")),
            (TierFilter::Cold, make_pill("Cold")),
        ];
        for (_, btn) in &tier_buttons {
            mode_bar.append(btn);
        }

        let spacer = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        mode_bar.append(&spacer);

        let status_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        status_box.set_valign(gtk4::Align::Center);
        let status_dot = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        status_dot.set_size_request(8, 8);
        status_dot.set_valign(gtk4::Align::Center);
        status_dot.add_css_class("bi-status-dot");
        let status_label = gtk4::Label::new(Some(l10n.daemon_offline_short()));
        status_label.add_css_class("caption");
        status_label.add_css_class("dim-label");
        status_label.set_ellipsize(pango::EllipsizeMode::End);
        status_box.append(&status_dot);
        status_box.append(&status_label);
        mode_bar.append(&status_box);

        root_card.append(&mode_bar);
        root_card.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));

        // 3. Split Results Body (Left 455px List + Right Inspector/Preview)
        let body = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        body.set_vexpand(true);

        let list_stack = gtk4::Stack::new();
        list_stack.set_size_request(455, -1);
        list_stack.set_vexpand(true);

        let list_scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vscrollbar_policy(gtk4::PolicyType::Automatic)
            .vexpand(true)
            .build();
        let results_list = gtk4::ListBox::new();
        results_list.set_selection_mode(gtk4::SelectionMode::Single);
        results_list.set_activate_on_single_click(false);
        results_list.add_css_class("bi-results-list");
        results_list.set_margin_start(6);
        results_list.set_margin_end(6);
        results_list.set_margin_top(6);
        results_list.set_margin_bottom(6);
        list_scroll.set_child(Some(&results_list));
        list_stack.add_named(&list_scroll, Some("list"));

        // Empty state
        let empty_box = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        empty_box.set_halign(gtk4::Align::Center);
        empty_box.set_valign(gtk4::Align::Center);
        let empty_icon = gtk4::Image::from_icon_name("edit-find-symbolic");
        empty_icon.set_pixel_size(32);
        empty_icon.add_css_class("dim-label");
        let empty_label = gtk4::Label::new(Some(l10n.no_search_results()));
        empty_label.add_css_class("dim-label");
        empty_box.append(&empty_icon);
        empty_box.append(&empty_label);
        list_stack.add_named(&empty_box, Some("empty"));

        // Disconnected state
        let offline_box = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
        offline_box.set_halign(gtk4::Align::Center);
        offline_box.set_valign(gtk4::Align::Center);
        offline_box.set_margin_start(24);
        offline_box.set_margin_end(24);
        let offline_icon = gtk4::Image::from_icon_name("dialog-warning-symbolic");
        offline_icon.set_pixel_size(34);
        let offline_title = gtk4::Label::new(Some(l10n.daemon_offline_title()));
        offline_title.add_css_class("heading");
        let offline_err = gtk4::Label::new(None);
        offline_err.add_css_class("caption");
        offline_err.add_css_class("dim-label");
        offline_err.set_wrap(true);
        offline_err.set_justify(gtk4::Justification::Center);
        let reconnect_btn = gtk4::Button::with_label(l10n.daemon_reconnect_button());
        reconnect_btn.add_css_class("suggested-action");
        offline_box.append(&offline_icon);
        offline_box.append(&offline_title);
        offline_box.append(&offline_err);
        offline_box.append(&reconnect_btn);
        list_stack.add_named(&offline_box, Some("offline"));

        body.append(&list_stack);
        body.append(&gtk4::Separator::new(gtk4::Orientation::Vertical));

        // Right Inspector & Document Preview Pane
        let inspector_stack = gtk4::Stack::new();
        inspector_stack.set_hexpand(true);
        inspector_stack.set_vexpand(true);

        let inspector_empty = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        inspector_empty.set_halign(gtk4::Align::Center);
        inspector_empty.set_valign(gtk4::Align::Center);
        let insp_empty_icon = gtk4::Image::from_icon_name("document-properties-symbolic");
        insp_empty_icon.set_pixel_size(28);
        insp_empty_icon.add_css_class("dim-label");
        let inspector_empty_label = gtk4::Label::new(Some(l10n.select_item_hint()));
        inspector_empty_label.add_css_class("dim-label");
        inspector_empty_label.set_justify(gtk4::Justification::Center);
        inspector_empty.append(&insp_empty_icon);
        inspector_empty.append(&inspector_empty_label);
        inspector_stack.add_named(&inspector_empty, Some("empty"));

        let inspector_content = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
        inspector_content.set_margin_start(14);
        inspector_content.set_margin_end(14);
        inspector_content.set_margin_top(14);
        inspector_content.set_margin_bottom(12);

        let title_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
        let inspector_icon = gtk4::Image::from_icon_name("text-x-generic");
        inspector_icon.set_pixel_size(38);
        let title_col = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
        title_col.set_hexpand(true);
        let inspector_name = gtk4::Label::new(None);
        inspector_name.set_halign(gtk4::Align::Start);
        inspector_name.set_wrap(true);
        inspector_name.set_wrap_mode(pango::WrapMode::WordChar);
        inspector_name.set_lines(2);
        inspector_name.set_ellipsize(pango::EllipsizeMode::End);
        inspector_name.add_css_class("heading");
        let inspector_parent = gtk4::Label::new(None);
        inspector_parent.set_halign(gtk4::Align::Start);
        inspector_parent.set_ellipsize(pango::EllipsizeMode::Middle);
        inspector_parent.add_css_class("caption");
        inspector_parent.add_css_class("dim-label");
        title_col.append(&inspector_name);
        title_col.append(&inspector_parent);
        title_row.append(&inspector_icon);
        title_row.append(&title_col);
        inspector_content.append(&title_row);

        let actions_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        let btn_open = gtk4::Button::with_label(l10n.action_open());
        btn_open.add_css_class("suggested-action");
        btn_open.add_css_class("bi-action-btn");
        btn_open.set_can_focus(false);
        let btn_files = gtk4::Button::with_label(l10n.action_files());
        btn_files.add_css_class("bi-action-btn");
        btn_files.set_can_focus(false);
        let btn_copy = gtk4::Button::with_label(l10n.action_copy());
        btn_copy.add_css_class("bi-action-btn");
        btn_copy.set_can_focus(false);
        let btn_terminal = gtk4::Button::with_label(l10n.action_terminal());
        btn_terminal.add_css_class("bi-action-btn");
        btn_terminal.set_can_focus(false);
        actions_row.append(&btn_open);
        actions_row.append(&btn_files);
        actions_row.append(&btn_copy);
        actions_row.append(&btn_terminal);
        inspector_content.append(&actions_row);

        inspector_content.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));

        let meta_box = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
        inspector_content.append(&meta_box);

        let preview_header = gtk4::Label::new(Some(l10n.preview_title()));
        preview_header.set_halign(gtk4::Align::Start);
        preview_header.add_css_class("caption-heading");
        preview_header.add_css_class("dim-label");
        preview_header.set_visible(false);
        inspector_content.append(&preview_header);

        let preview_scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Automatic)
            .vscrollbar_policy(gtk4::PolicyType::Automatic)
            .vexpand(true)
            .build();
        preview_scroll.add_css_class("bi-preview-box");
        preview_scroll.set_visible(false);
        let preview_view = gtk4::TextView::new();
        preview_view.set_editable(false);
        preview_view.set_cursor_visible(false);
        preview_view.set_wrap_mode(gtk4::WrapMode::WordChar);
        preview_view.set_monospace(true);
        preview_view.set_top_margin(8);
        preview_view.set_bottom_margin(8);
        preview_view.set_left_margin(8);
        preview_view.set_right_margin(8);
        preview_view.add_css_class("bi-preview-text");
        preview_scroll.set_child(Some(&preview_view));
        inspector_content.append(&preview_scroll);

        inspector_stack.add_named(&inspector_content, Some("detail"));
        body.append(&inspector_stack);

        root_card.append(&body);
        root_card.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));

        // 4. Footer Key Hints Bar
        let footer = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
        footer.add_css_class("bi-footer-bar");
        footer.set_margin_start(14);
        footer.set_margin_end(14);
        footer.set_margin_top(7);
        footer.set_margin_bottom(7);

        let make_hint = |keys: &str, text: &str| -> (gtk4::Box, gtk4::Label) {
            let b = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
            let k = gtk4::Label::new(Some(keys));
            k.add_css_class("bi-keycap");
            let l = gtk4::Label::new(Some(text));
            l.add_css_class("caption");
            l.add_css_class("dim-label");
            b.append(&k);
            b.append(&l);
            (b, l)
        };

        let (b_open, hint_open) = make_hint("↵", l10n.hint_open());
        let (b_files, hint_files) = make_hint("Ctrl+↵", l10n.hint_files());
        let (b_copy, hint_copy) = make_hint("Ctrl+Shift+C", l10n.hint_copy_path());
        let (b_term, hint_terminal) = make_hint("Ctrl+T", l10n.hint_terminal());
        let footer_spacer = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        footer_spacer.set_hexpand(true);
        let (b_mode, hint_mode) = make_hint("Tab", l10n.hint_switch_mode());
        let (b_close, hint_close) = make_hint("Esc", l10n.hint_close());

        footer.append(&b_open);
        footer.append(&b_files);
        footer.append(&b_copy);
        footer.append(&b_term);
        footer.append(&footer_spacer);
        footer.append(&b_mode);
        footer.append(&b_close);
        root_card.append(&footer);

        let inner = Rc::new(LauncherInner {
            window: window.clone(),
            toast_overlay,
            client,
            search_icon,
            search_entry,
            clear_btn,
            latency_label,
            settings_btn,
            mode_buttons,
            tier_buttons,
            status_dot,
            status_label,
            list_stack,
            results_list,
            empty_label,
            offline_title,
            offline_err,
            reconnect_btn,
            inspector_stack,
            inspector_empty_label,
            inspector_icon,
            inspector_name,
            inspector_parent,
            btn_open,
            btn_files,
            btn_copy,
            btn_terminal,
            meta_box,
            preview_header,
            preview_scroll,
            preview_view,
            hint_open,
            hint_files,
            hint_copy,
            hint_terminal,
            hint_mode,
            hint_close,
            lang: Cell::new(lang),
            mode: Cell::new(UiSearchMode::All),
            tier_filter: Cell::new(TierFilter::All),
            daemon_connected: Cell::new(false),
            selected_index: Cell::new(0),
            hits: RefCell::new(Vec::new()),
            recent_events: RefCell::new(Vec::new()),
            status: RefCell::new(None),
            search_seq: Arc::new(AtomicU64::new(0)),
            preview_seq: Arc::new(AtomicU64::new(0)),
            debounce_source: RefCell::new(None),
            on_open_settings,
        });

        let launcher = Self {
            window,
            inner: Rc::clone(&inner),
        };
        launcher.wire_signals();
        launcher.update_pill_styles();
        launcher
    }

    fn wire_signals(&self) {
        let inner = Rc::clone(&self.inner);

        // Search text changed -> debounce 55ms
        {
            let inner_c = Rc::clone(&inner);
            inner.search_entry.connect_changed(move |entry| {
                let text = entry.text();
                inner_c.clear_btn.set_visible(!text.is_empty());
                inner_c.selected_index.set(0);
                schedule_search(&inner_c);
            });
        }

        // Plain Enter via `activate` (ONLY fires after Korean IBus/Fcitx5 IME commits composition!)
        {
            let inner_c = Rc::clone(&inner);
            inner.search_entry.connect_activate(move |_| {
                open_selected(&inner_c);
            });
        }

        // Clear button
        {
            let inner_c = Rc::clone(&inner);
            inner.clear_btn.connect_clicked(move |_| {
                inner_c.search_entry.set_text("");
                inner_c.search_entry.grab_focus();
            });
        }

        // Settings gear button
        {
            let inner_c = Rc::clone(&inner);
            inner.settings_btn.connect_clicked(move |_| {
                (inner_c.on_open_settings)();
            });
        }

        // Mode pills
        for (mode, btn) in &inner.mode_buttons {
            let inner_c = Rc::clone(&inner);
            let mode = *mode;
            btn.connect_clicked(move |_| {
                set_mode(&inner_c, mode);
            });
        }

        // Tier pills
        for (tf, btn) in &inner.tier_buttons {
            let inner_c = Rc::clone(&inner);
            let tf = *tf;
            btn.connect_clicked(move |_| {
                set_tier_filter(&inner_c, tf);
            });
        }

        // Row selection & double-click activation
        {
            let inner_c = Rc::clone(&inner);
            inner.results_list.connect_row_selected(move |_, row| {
                if let Some(row) = row {
                    let idx = row.index();
                    if idx >= 0 {
                        inner_c.selected_index.set(idx as usize);
                        update_inspector(&inner_c);
                    }
                }
            });
        }
        {
            let inner_c = Rc::clone(&inner);
            inner.results_list.connect_row_activated(move |_, row| {
                let idx = row.index();
                if idx >= 0 {
                    inner_c.selected_index.set(idx as usize);
                    open_selected(&inner_c);
                }
            });
        }

        // Inspector action buttons
        {
            let inner_c = Rc::clone(&inner);
            inner.btn_open.connect_clicked(move |_| open_selected(&inner_c));
        }
        {
            let inner_c = Rc::clone(&inner);
            inner
                .btn_files
                .connect_clicked(move |_| reveal_selected(&inner_c));
        }
        {
            let inner_c = Rc::clone(&inner);
            inner
                .btn_copy
                .connect_clicked(move |_| copy_selected_path(&inner_c));
        }
        {
            let inner_c = Rc::clone(&inner);
            inner
                .btn_terminal
                .connect_clicked(move |_| open_selected_in_terminal(&inner_c));
        }

        // Reconnect daemon button
        {
            let inner_c = Rc::clone(&inner);
            inner.reconnect_btn.connect_clicked(move |_| {
                reconnect_and_refresh(&inner_c);
            });
        }

        // Window keyboard navigation controller (capture phase ONLY for navigation & Ctrl shortcuts;
        // never intercepts plain printable characters or plain Return so Korean IME stays 100% smooth)
        let key_ctrl = gtk4::EventControllerKey::new();
        key_ctrl.set_propagation_phase(gtk4::PropagationPhase::Capture);
        {
            let inner = Rc::clone(&inner);
            key_ctrl.connect_key_pressed(move |_, keyval, _keycode, state| {
                let ctrl = state.contains(gdk::ModifierType::CONTROL_MASK);
                let shift = state.contains(gdk::ModifierType::SHIFT_MASK);

                match keyval {
                    gdk::Key::Escape => {
                        inner.window.set_visible(false);
                        glib::Propagation::Stop
                    }
                    gdk::Key::Down => {
                        move_selection(&inner, 1);
                        glib::Propagation::Stop
                    }
                    gdk::Key::Up => {
                        move_selection(&inner, -1);
                        glib::Propagation::Stop
                    }
                    gdk::Key::Tab | gdk::Key::ISO_Left_Tab => {
                        let next = inner.mode.get().next();
                        set_mode(&inner, next);
                        glib::Propagation::Stop
                    }
                    gdk::Key::Return | gdk::Key::KP_Enter if ctrl => {
                        reveal_selected(&inner);
                        glib::Propagation::Stop
                    }
                    gdk::Key::n | gdk::Key::N if ctrl => {
                        move_selection(&inner, 1);
                        glib::Propagation::Stop
                    }
                    gdk::Key::p | gdk::Key::P if ctrl => {
                        move_selection(&inner, -1);
                        glib::Propagation::Stop
                    }
                    gdk::Key::t | gdk::Key::T if ctrl => {
                        open_selected_in_terminal(&inner);
                        glib::Propagation::Stop
                    }
                    gdk::Key::c | gdk::Key::C if ctrl && shift => {
                        copy_selected_path(&inner);
                        glib::Propagation::Stop
                    }
                    gdk::Key::c | gdk::Key::C if ctrl => {
                        // Copy selected file path if the search entry has no text selection
                        if inner.search_entry.selection_bounds().is_none() {
                            copy_selected_path(&inner);
                            glib::Propagation::Stop
                        } else {
                            glib::Propagation::Proceed
                        }
                    }
                    gdk::Key::l | gdk::Key::L if ctrl => {
                        inner.search_entry.grab_focus();
                        inner.search_entry.select_region(0, -1);
                        glib::Propagation::Stop
                    }
                    _ => glib::Propagation::Proceed,
                }
            });
        }
        inner.window.add_controller(key_ctrl);
    }

    pub fn toggle(&self) {
        if self.window.is_visible() {
            self.window.set_visible(false);
        } else {
            self.present_with_state(None, None);
        }
    }

    pub fn present_with_state(&self, mode: Option<UiSearchMode>, tier: Option<TierFilter>) {
        if let Some(m) = mode {
            self.inner.mode.set(m);
        }
        if let Some(t) = tier {
            self.inner.tier_filter.set(t);
        }
        self.update_pill_styles();
        self.window.present();
        self.inner.search_entry.grab_focus();
        self.inner.search_entry.select_region(0, -1);

        if !self.inner.daemon_connected.get() {
            reconnect_and_refresh(&self.inner);
        } else {
            perform_search_now(&self.inner);
        }
    }

    pub fn apply_status(&self, status: Option<IndexStatus>, connected: bool) {
        self.inner.daemon_connected.set(connected);
        *self.inner.status.borrow_mut() = status;
        update_status_bar(&self.inner);
        if !connected {
            self.inner.list_stack.set_visible_child_name("offline");
        }
    }

    pub fn set_language(&self, lang: AppLanguage) {
        self.inner.lang.set(lang);
        let l10n = L10n::from_pref(lang);
        self.inner
            .search_entry
            .set_placeholder_text(Some(l10n.search_placeholder()));
        self.inner
            .settings_btn
            .set_tooltip_text(Some(l10n.settings_window_title()));

        for (m, btn) in &self.inner.mode_buttons {
            btn.set_label(l10n.search_mode_label(*m));
        }
        self.inner.tier_buttons[0].1.set_label(l10n.all_label());

        self.inner.offline_title.set_label(l10n.daemon_offline_title());
        self.inner
            .reconnect_btn
            .set_label(l10n.daemon_reconnect_button());
        self.inner
            .inspector_empty_label
            .set_label(l10n.select_item_hint());
        self.inner.btn_open.set_label(l10n.action_open());
        self.inner.btn_files.set_label(l10n.action_files());
        self.inner.btn_copy.set_label(l10n.action_copy());
        self.inner.btn_terminal.set_label(l10n.action_terminal());
        self.inner.preview_header.set_label(l10n.preview_title());

        self.inner.hint_open.set_label(l10n.hint_open());
        self.inner.hint_files.set_label(l10n.hint_files());
        self.inner.hint_copy.set_label(l10n.hint_copy_path());
        self.inner.hint_terminal.set_label(l10n.hint_terminal());
        self.inner.hint_mode.set_label(l10n.hint_switch_mode());
        self.inner.hint_close.set_label(l10n.hint_close());

        update_status_bar(&self.inner);
        rebuild_results_list(&self.inner);
        update_inspector(&self.inner);
    }

    pub fn show_toast(&self, msg: &str) {
        show_toast_inner(&self.inner, msg);
    }

    fn update_pill_styles(&self) {
        update_pill_styles_inner(&self.inner);
    }
}

fn show_toast_inner(inner: &LauncherInner, msg: &str) {
    let toast = adw::Toast::builder().title(msg).timeout(2).build();
    inner.toast_overlay.add_toast(toast);
}

fn update_pill_styles_inner(inner: &LauncherInner) {
    let cur_mode = inner.mode.get();
    let cur_tier = inner.tier_filter.get();

    inner.search_icon.set_icon_name(Some(
        if cur_mode == UiSearchMode::Recent {
            "document-open-recent-symbolic"
        } else {
            "system-search-symbolic"
        },
    ));

    for (m, btn) in &inner.mode_buttons {
        if *m == cur_mode {
            btn.add_css_class("bi-pill-active");
        } else {
            btn.remove_css_class("bi-pill-active");
        }
    }

    for (tf, btn) in &inner.tier_buttons {
        btn.remove_css_class("bi-pill-active");
        btn.remove_css_class("bi-tier-hot-active");
        btn.remove_css_class("bi-tier-warm-active");
        btn.remove_css_class("bi-tier-cold-active");
        if *tf == cur_tier {
            match tf {
                TierFilter::All => btn.add_css_class("bi-pill-active"),
                TierFilter::Hot => btn.add_css_class("bi-tier-hot-active"),
                TierFilter::Warm => btn.add_css_class("bi-tier-warm-active"),
                TierFilter::Cold => btn.add_css_class("bi-tier-cold-active"),
            }
        }
    }
}

fn update_status_bar(inner: &LauncherInner) {
    let l10n = L10n::from_pref(inner.lang.get());
    let connected = inner.daemon_connected.get();
    let status = inner.status.borrow();

    inner.status_dot.remove_css_class("bi-dot-green");
    inner.status_dot.remove_css_class("bi-dot-blue");
    inner.status_dot.remove_css_class("bi-dot-red");

    if !connected {
        inner.status_dot.add_css_class("bi-dot-red");
        inner.status_label.set_label(l10n.daemon_offline_short());
    } else if let Some(ref st) = *status {
        if st.indexing {
            inner.status_dot.add_css_class("bi-dot-blue");
            inner
                .status_label
                .set_label(&l10n.indexing_count_summary(st.current_scan_scanned));
        } else {
            inner.status_dot.add_css_class("bi-dot-green");
            inner
                .status_label
                .set_label(&l10n.indexed_active_summary(st.total_entries));
        }
    } else {
        inner.status_dot.add_css_class("bi-dot-green");
        inner.status_label.set_label(l10n.connected_short());
    }
}

fn set_mode(inner: &Rc<LauncherInner>, mode: UiSearchMode) {
    inner.mode.set(mode);
    inner.selected_index.set(0);
    update_pill_styles_inner(inner);
    perform_search_now(inner);
}

fn set_tier_filter(inner: &Rc<LauncherInner>, tf: TierFilter) {
    inner.tier_filter.set(tf);
    inner.selected_index.set(0);
    update_pill_styles_inner(inner);
    perform_search_now(inner);
}

fn schedule_search(inner: &Rc<LauncherInner>) {
    if let Some(src) = inner.debounce_source.borrow_mut().take() {
        src.remove();
    }
    let inner_clone = Rc::clone(inner);
    let source_id = glib::timeout_add_local_once(std::time::Duration::from_millis(55), move || {
        *inner_clone.debounce_source.borrow_mut() = None;
        perform_search_now(&inner_clone);
    });
    *inner.debounce_source.borrow_mut() = Some(source_id);
}

fn reconnect_and_refresh(inner: &Rc<LauncherInner>) {
    let client = inner.client.clone();
    let inner_clone = Rc::clone(inner);
    let (tx, rx) = async_channel::bounded::<(bool, Option<IndexStatus>)>(1);

    std::thread::spawn(move || {
        let ok = client.ensure_daemon_running();
        let st = if ok { client.status().ok() } else { None };
        let _ = tx.send_blocking((ok, st));
    });

    glib::MainContext::default().spawn_local(async move {
        if let Ok((ok, st)) = rx.recv().await {
            inner_clone.daemon_connected.set(ok);
            *inner_clone.status.borrow_mut() = st;
            update_status_bar(&inner_clone);
            if ok {
                perform_search_now(&inner_clone);
            } else {
                inner_clone.list_stack.set_visible_child_name("offline");
            }
        }
    });
}

fn perform_search_now(inner: &Rc<LauncherInner>) {
    let seq = inner.search_seq.fetch_add(1, Ordering::SeqCst) + 1;
    let query = inner.search_entry.text().to_string();
    let mode = inner.mode.get();
    let tier_filter = inner.tier_filter.get();
    let client = inner.client.clone();
    let inner_clone = Rc::clone(inner);

    if mode == UiSearchMode::Recent {
        let (tx, rx) = async_channel::bounded::<Result<Vec<ChangeEvent>, String>>(1);
        std::thread::spawn(move || {
            let res = client
                .recent_changes(80, tier_filter)
                .map_err(|e| e.to_string());
            let _ = tx.send_blocking(res);
        });
        glib::MainContext::default().spawn_local(async move {
            if inner_clone.search_seq.load(Ordering::SeqCst) != seq {
                return;
            }
            match rx.recv().await {
                Ok(Ok(events)) => {
                    inner_clone.daemon_connected.set(true);
                    inner_clone.latency_label.set_visible(false);
                    *inner_clone.recent_events.borrow_mut() = events;
                    update_status_bar(&inner_clone);
                    rebuild_results_list(&inner_clone);
                    update_inspector(&inner_clone);
                }
                Ok(Err(err)) => {
                    inner_clone.daemon_connected.set(false);
                    inner_clone.offline_err.set_label(&err);
                    inner_clone.list_stack.set_visible_child_name("offline");
                    update_status_bar(&inner_clone);
                }
                Err(_) => {}
            }
        });
        return;
    }

    let (tx, rx) = async_channel::bounded::<Result<betterindex::models::SearchResponse, String>>(1);
    std::thread::spawn(move || {
        let res = client
            .search(&query, mode, tier_filter, 50)
            .map_err(|e| e.to_string());
        let _ = tx.send_blocking(res);
    });

    glib::MainContext::default().spawn_local(async move {
        if inner_clone.search_seq.load(Ordering::SeqCst) != seq {
            return;
        }
        match rx.recv().await {
            Ok(Ok(resp)) => {
                inner_clone.daemon_connected.set(true);
                inner_clone
                    .latency_label
                    .set_label(&format!("{:.1} ms", resp.elapsed_ms));
                inner_clone.latency_label.set_visible(true);
                *inner_clone.hits.borrow_mut() = resp.hits;
                update_status_bar(&inner_clone);
                rebuild_results_list(&inner_clone);
                update_inspector(&inner_clone);
            }
            Ok(Err(err)) => {
                inner_clone.daemon_connected.set(false);
                inner_clone.latency_label.set_visible(false);
                inner_clone.offline_err.set_label(&err);
                inner_clone.list_stack.set_visible_child_name("offline");
                update_status_bar(&inner_clone);
            }
            Err(_) => {}
        }
    });
}

fn filtered_recent_events(inner: &LauncherInner) -> Vec<ChangeEvent> {
    let q = inner.search_entry.text().trim().to_lowercase();
    let all = inner.recent_events.borrow();
    if q.is_empty() {
        return all.clone();
    }
    all.iter()
        .filter(|e| e.name.to_lowercase().contains(&q) || e.path.to_lowercase().contains(&q))
        .cloned()
        .collect()
}

fn active_item_count(inner: &LauncherInner) -> usize {
    if inner.mode.get() == UiSearchMode::Recent {
        filtered_recent_events(inner).len()
    } else {
        inner.hits.borrow().len()
    }
}

fn selected_path(inner: &LauncherInner) -> Option<String> {
    let idx = inner.selected_index.get();
    if inner.mode.get() == UiSearchMode::Recent {
        let items = filtered_recent_events(inner);
        items.get(idx).map(|e| e.path.clone())
    } else {
        inner.hits.borrow().get(idx).map(|h| h.path.clone())
    }
}

fn rebuild_results_list(inner: &Rc<LauncherInner>) {
    let l10n = L10n::from_pref(inner.lang.get());
    while let Some(child) = inner.results_list.first_child() {
        inner.results_list.remove(&child);
    }

    if !inner.daemon_connected.get() {
        inner.list_stack.set_visible_child_name("offline");
        return;
    }

    if inner.mode.get() == UiSearchMode::Recent {
        let items = filtered_recent_events(inner);
        if items.is_empty() {
            inner.empty_label.set_label(l10n.no_realtime_events());
            inner.list_stack.set_visible_child_name("empty");
            return;
        }
        for ev in &items {
            inner.results_list.append(&build_change_row(ev, l10n));
        }
        let clamped = inner.selected_index.get().min(items.len() - 1);
        inner.selected_index.set(clamped);
        if let Some(row) = inner.results_list.row_at_index(clamped as i32) {
            inner.results_list.select_row(Some(&row));
        }
        inner.list_stack.set_visible_child_name("list");
        return;
    }

    let hits = inner.hits.borrow();
    if hits.is_empty() {
        let query_empty = inner.search_entry.text().trim().is_empty();
        inner.empty_label.set_label(if query_empty {
            l10n.no_recent_files()
        } else {
            l10n.no_search_results()
        });
        inner.list_stack.set_visible_child_name("empty");
        return;
    }

    for hit in hits.iter() {
        inner.results_list.append(&build_hit_row(hit, l10n));
    }

    let clamped = inner.selected_index.get().min(hits.len() - 1);
    inner.selected_index.set(clamped);
    if let Some(row) = inner.results_list.row_at_index(clamped as i32) {
        inner.results_list.select_row(Some(&row));
    }
    inner.list_stack.set_visible_child_name("list");
}

fn build_hit_row(hit: &SearchHit, l10n: L10n) -> gtk4::ListBoxRow {
    let row = gtk4::ListBoxRow::new();
    row.add_css_class("bi-hit-row");

    let hbox = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    hbox.set_margin_start(8);
    hbox.set_margin_end(8);
    hbox.set_margin_top(6);
    hbox.set_margin_bottom(6);

    let icon = icon_for_path(&hit.path, hit.is_dir, 24);
    hbox.append(&icon);

    let col = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
    col.set_hexpand(true);

    let top = gtk4::Box::new(gtk4::Orientation::Horizontal, 5);
    let name = gtk4::Label::new(Some(&hit.name));
    name.set_halign(gtk4::Align::Start);
    name.set_hexpand(true);
    name.set_ellipsize(pango::EllipsizeMode::End);
    name.add_css_class("bi-row-name");

    let tier_badge = gtk4::Label::new(Some(tier_short_badge(hit.tier)));
    tier_badge.add_css_class("bi-tier-badge");
    tier_badge.add_css_class(match hit.tier {
        IndexTier::Hot => "bi-badge-hot",
        IndexTier::Warm => "bi-badge-warm",
        IndexTier::Cold => "bi-badge-cold",
    });

    let match_badge = gtk4::Label::new(Some(l10n.match_badge(&hit.match_source)));
    match_badge.add_css_class("bi-match-badge");

    let time_lbl = gtk4::Label::new(Some(&l10n.relative_time(hit.mtime)));
    time_lbl.add_css_class("caption");
    time_lbl.add_css_class("dim-label");

    top.append(&name);
    top.append(&tier_badge);
    top.append(&match_badge);
    top.append(&time_lbl);
    col.append(&top);

    let parent_lbl = gtk4::Label::new(Some(&shorten_home(&hit.parent_path)));
    parent_lbl.set_halign(gtk4::Align::Start);
    parent_lbl.set_ellipsize(pango::EllipsizeMode::Middle);
    parent_lbl.add_css_class("caption");
    parent_lbl.add_css_class("dim-label");
    col.append(&parent_lbl);

    if let Some(ref snip) = hit.snippet {
        if !snip.is_empty() {
            let snip_lbl = gtk4::Label::new(None);
            snip_lbl.set_markup(&snippet_to_pango_markup(snip));
            snip_lbl.set_halign(gtk4::Align::Start);
            snip_lbl.set_ellipsize(pango::EllipsizeMode::End);
            snip_lbl.set_lines(2);
            snip_lbl.set_wrap(true);
            snip_lbl.add_css_class("caption");
            snip_lbl.add_css_class("bi-snippet");
            col.append(&snip_lbl);
        }
    }

    hbox.append(&col);
    row.set_child(Some(&hbox));
    row
}

fn build_change_row(ev: &ChangeEvent, l10n: L10n) -> gtk4::ListBoxRow {
    let row = gtk4::ListBoxRow::new();
    row.add_css_class("bi-hit-row");

    let hbox = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    hbox.set_margin_start(8);
    hbox.set_margin_end(8);
    hbox.set_margin_top(6);
    hbox.set_margin_bottom(6);

    let badge = gtk4::Label::new(Some(l10n.change_badge(ev.event_type)));
    badge.set_valign(gtk4::Align::Center);
    badge.add_css_class("bi-event-badge");
    badge.add_css_class(match ev.event_type {
        ChangeKind::Created => "bi-ev-created",
        ChangeKind::Modified => "bi-ev-modified",
        ChangeKind::Deleted => "bi-ev-deleted",
        ChangeKind::Renamed => "bi-ev-renamed",
    });
    hbox.append(&badge);

    let col = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
    col.set_hexpand(true);

    let top = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    let name = gtk4::Label::new(Some(&ev.name));
    name.set_halign(gtk4::Align::Start);
    name.set_hexpand(true);
    name.set_ellipsize(pango::EllipsizeMode::End);
    name.add_css_class("bi-row-name");

    let tier_badge = gtk4::Label::new(Some(tier_short_badge(ev.tier)));
    tier_badge.add_css_class("bi-tier-badge");
    tier_badge.add_css_class(match ev.tier {
        IndexTier::Hot => "bi-badge-hot",
        IndexTier::Warm => "bi-badge-warm",
        IndexTier::Cold => "bi-badge-cold",
    });

    let time_lbl = gtk4::Label::new(Some(&l10n.relative_time(ev.timestamp)));
    time_lbl.add_css_class("caption");
    time_lbl.add_css_class("dim-label");

    top.append(&name);
    top.append(&tier_badge);
    top.append(&time_lbl);
    col.append(&top);

    let path_lbl = gtk4::Label::new(Some(&shorten_home(&ev.path)));
    path_lbl.set_halign(gtk4::Align::Start);
    path_lbl.set_ellipsize(pango::EllipsizeMode::Middle);
    path_lbl.add_css_class("caption");
    path_lbl.add_css_class("dim-label");
    col.append(&path_lbl);

    hbox.append(&col);
    row.set_child(Some(&hbox));
    row
}

fn update_inspector(inner: &Rc<LauncherInner>) {
    let l10n = L10n::from_pref(inner.lang.get());
    let Some(path) = selected_path(inner) else {
        inner.inspector_stack.set_visible_child_name("empty");
        return;
    };

    inner.inspector_stack.set_visible_child_name("detail");

    let p = Path::new(&path);
    let file_name = p
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&path);
    let parent_dir = p
        .parent()
        .map(|d| shorten_home(&d.to_string_lossy()))
        .unwrap_or_default();

    inner.inspector_name.set_label(file_name);
    inner.inspector_parent.set_label(&parent_dir);

    while let Some(child) = inner.meta_box.first_child() {
        inner.meta_box.remove(&child);
    }

    let add_meta = |label: &str, value: &str| {
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let l = gtk4::Label::new(Some(label));
        l.set_xalign(0.0);
        l.set_width_chars(8);
        l.add_css_class("caption");
        l.add_css_class("dim-label");
        let v = gtk4::Label::new(Some(value));
        v.set_xalign(0.0);
        v.set_ellipsize(pango::EllipsizeMode::End);
        v.set_hexpand(true);
        v.add_css_class("caption");
        row.append(&l);
        row.append(&v);
        inner.meta_box.append(&row);
    };

    let idx = inner.selected_index.get();
    let is_dir;
    if inner.mode.get() == UiSearchMode::Recent {
        let events = filtered_recent_events(inner);
        if let Some(ev) = events.get(idx) {
            is_dir = ev.is_dir;
            add_meta(l10n.meta_tier(), tier_label(ev.tier));
            add_meta(l10n.meta_event(), l10n.change_badge(ev.event_type));
            add_meta(l10n.meta_time(), &l10n.relative_time(ev.timestamp));
            if let Some(ref old) = ev.old_path {
                add_meta(l10n.meta_old_path(), &shorten_home(old));
            }
        } else {
            is_dir = p.is_dir();
        }
    } else {
        let hits = inner.hits.borrow();
        if let Some(hit) = hits.get(idx) {
            is_dir = hit.is_dir;
            add_meta(l10n.meta_tier(), tier_label(hit.tier));
            let size_str = if hit.is_dir {
                l10n.folder_label().to_string()
            } else {
                format_bytes(hit.size.max(0) as u64)
            };
            add_meta(l10n.meta_size(), &size_str);
            add_meta(l10n.meta_modified(), &l10n.relative_time(hit.mtime));
            add_meta(l10n.meta_match(), l10n.match_badge(&hit.match_source));
            if !hit.ext.is_empty() {
                add_meta(l10n.meta_type(), &format!(".{}", hit.ext));
            }
        } else {
            is_dir = p.is_dir();
        }
    }

    set_image_for_path(&inner.inspector_icon, &path, is_dir);

    // Load live preview asynchronously
    inner.preview_header.set_visible(false);
    inner.preview_scroll.set_visible(false);
    if is_dir {
        return;
    }

    let seq = inner.preview_seq.fetch_add(1, Ordering::SeqCst) + 1;
    let client = inner.client.clone();
    let inner_clone = Rc::clone(inner);
    let (tx, rx) = async_channel::bounded::<Option<String>>(1);

    std::thread::spawn(move || {
        let text = client.get_preview(&path, 4000);
        let _ = tx.send_blocking(text);
    });

    glib::MainContext::default().spawn_local(async move {
        if inner_clone.preview_seq.load(Ordering::SeqCst) != seq {
            return;
        }
        if let Ok(Some(text)) = rx.recv().await {
            if !text.trim().is_empty() {
                inner_clone.preview_view.buffer().set_text(&text);
                inner_clone.preview_header.set_visible(true);
                inner_clone.preview_scroll.set_visible(true);
            }
        }
    });
}

fn move_selection(inner: &Rc<LauncherInner>, delta: isize) {
    let count = active_item_count(inner);
    if count == 0 {
        return;
    }
    let cur = inner.selected_index.get() as isize;
    let next = (cur + delta).rem_euclid(count as isize) as usize;
    inner.selected_index.set(next);
    if let Some(row) = inner.results_list.row_at_index(next as i32) {
        inner.results_list.select_row(Some(&row));
        row.grab_focus();
        // Immediately keep keyboard typing focus inside search entry
        inner.search_entry.grab_focus();
        // Keep caret at end without selecting all
        let len = inner.search_entry.text().chars().count() as i32;
        inner.search_entry.set_position(len);
    }
    update_inspector(inner);
}

fn open_selected(inner: &Rc<LauncherInner>) {
    let l10n = L10n::from_pref(inner.lang.get());
    let Some(path) = selected_path(inner) else {
        return;
    };
    if !Path::new(&path).exists() {
        show_toast_inner(inner, l10n.toast_file_missing());
        return;
    }
    match actions::open_file(&path, None) {
        Ok(_) => inner.window.set_visible(false),
        Err(e) => show_toast_inner(inner, &e.to_string()),
    }
}

fn reveal_selected(inner: &Rc<LauncherInner>) {
    let l10n = L10n::from_pref(inner.lang.get());
    let Some(path) = selected_path(inner) else {
        return;
    };
    if !Path::new(&path).exists() {
        show_toast_inner(inner, l10n.toast_file_missing());
        return;
    }
    match actions::reveal_in_finder(&path) {
        Ok(_) => inner.window.set_visible(false),
        Err(e) => show_toast_inner(inner, &e.to_string()),
    }
}

fn copy_selected_path(inner: &Rc<LauncherInner>) {
    let l10n = L10n::from_pref(inner.lang.get());
    let Some(path) = selected_path(inner) else {
        return;
    };
    if let Some(display) = gdk::Display::default() {
        display.clipboard().set_text(&path);
        show_toast_inner(inner, l10n.toast_path_copied());
    }
}

fn open_selected_in_terminal(inner: &Rc<LauncherInner>) {
    let l10n = L10n::from_pref(inner.lang.get());
    let Some(path) = selected_path(inner) else {
        return;
    };
    if !Path::new(&path).exists() {
        show_toast_inner(inner, l10n.toast_file_missing());
        return;
    }
    match actions::open_in_terminal(&path) {
        Ok(_) => inner.window.set_visible(false),
        Err(e) => show_toast_inner(inner, &e.to_string()),
    }
}

fn icon_for_path(path: &str, is_dir: bool, size: i32) -> gtk4::Image {
    let img = gtk4::Image::new();
    img.set_pixel_size(size);
    set_image_for_path(&img, path, is_dir);
    img
}

fn set_image_for_path(img: &gtk4::Image, path: &str, is_dir: bool) {
    if is_dir {
        img.set_icon_name(Some("folder"));
        return;
    }
    let (ctype, _uncertain) = gio::content_type_guess(Some(path), &[]);
    let gicon = gio::content_type_get_icon(&ctype);
    img.set_from_gicon(&gicon);
}

fn snippet_to_pango_markup(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 32);
    for (idx, part) in raw.split('«').enumerate() {
        if idx == 0 {
            out.push_str(&glib::markup_escape_text(part));
        } else if let Some((hi, rest)) = part.split_once('»') {
            out.push_str("<b>");
            out.push_str(&glib::markup_escape_text(hi));
            out.push_str("</b>");
            out.push_str(&glib::markup_escape_text(rest));
        } else {
            out.push_str(&glib::markup_escape_text(part));
        }
    }
    out
}
