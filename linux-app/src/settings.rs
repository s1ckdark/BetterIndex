use crate::ipc_client::{
    DaemonClient, is_desktop_autostart_enabled, is_systemd_service_installed, mcp_config_json,
    set_desktop_autostart, set_systemd_service,
};
use crate::l10n::{INTERVAL_PRESETS, L10n, format_bytes};
use crate::shortcut::{
    QUICK_PRESETS, apply_gnome_shortcut, format_accelerator_display, key_event_to_accelerator,
};
use crate::ui_prefs::{AppLanguage, UiPrefs};
use betterindex::actions;
use betterindex::config::Config;
use betterindex::models::{IndexStatus, IndexTier, SyncMode};
use gtk4::gdk;
use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

pub struct SettingsCallbacks {
    pub on_language_changed: Rc<dyn Fn(AppLanguage)>,
    pub on_shortcut_changed: Rc<dyn Fn(String)>,
    pub on_status_updated: Rc<dyn Fn(IndexStatus)>,
}

#[derive(Clone)]
pub struct SettingsWindow {
    pub window: adw::Window,
    client: DaemonClient,
    prefs: Rc<RefCell<UiPrefs>>,
    callbacks: Rc<SettingsCallbacks>,
    active_tab: Rc<RefCell<String>>,
    selected_tier: Rc<Cell<IndexTier>>,
    toast_overlay: Rc<RefCell<Option<adw::ToastOverlay>>>,
}

impl SettingsWindow {
    pub fn new(
        app: &adw::Application,
        client: DaemonClient,
        prefs: Rc<RefCell<UiPrefs>>,
        callbacks: SettingsCallbacks,
    ) -> Self {
        let l10n = L10n::from_pref(prefs.borrow().language);
        let window = adw::Window::builder()
            .application(app)
            .title(l10n.settings_window_title())
            .default_width(720)
            .default_height(610)
            .hide_on_close(true)
            .build();

        Self {
            window,
            client,
            prefs,
            callbacks: Rc::new(callbacks),
            active_tab: Rc::new(RefCell::new("tiers".to_string())),
            selected_tier: Rc::new(Cell::new(IndexTier::Hot)),
            toast_overlay: Rc::new(RefCell::new(None)),
        }
    }

    pub fn present(&self) {
        self.load_and_rebuild();
        self.window.present();
    }

    fn load_and_rebuild(&self) {
        let client = self.client.clone();
        let this = self.clone();
        let (tx, rx) = async_channel::bounded::<(Config, Option<IndexStatus>)>(1);

        std::thread::spawn(move || {
            let cfg = client
                .get_config()
                .or_else(|_| Config::load_or_create(None))
                .unwrap_or_default();
            let status = client.status().ok();
            let _ = tx.send_blocking((cfg, status));
        });

        glib::MainContext::default().spawn_local(async move {
            if let Ok((cfg, status)) = rx.recv().await {
                if let Some(ref st) = status {
                    (this.callbacks.on_status_updated)(st.clone());
                }
                this.build_ui(cfg, status);
            }
        });
    }

    fn build_ui(&self, cfg: Config, status: Option<IndexStatus>) {
        let lang = self.prefs.borrow().language;
        let l10n = L10n::from_pref(lang);
        self.window.set_title(Some(l10n.settings_window_title()));

        let editable_cfg = Rc::new(RefCell::new(cfg));

        let toast_overlay = adw::ToastOverlay::new();
        *self.toast_overlay.borrow_mut() = Some(toast_overlay.clone());

        let toolbar_view = adw::ToolbarView::new();
        let header = adw::HeaderBar::new();
        let stack = adw::ViewStack::new();
        let switcher = adw::ViewSwitcher::builder()
            .stack(&stack)
            .policy(adw::ViewSwitcherPolicy::Wide)
            .build();
        header.set_title_widget(Some(&switcher));
        toolbar_view.add_top_bar(&header);

        // Shared save helper across Tiers & Exclusions tabs
        let exclude_buffer = gtk4::TextBuffer::new(None);
        {
            let joined = editable_cfg.borrow().exclude_patterns.join("\n");
            exclude_buffer.set_text(&joined);
        }

        let save_all: Rc<dyn Fn(Option<gtk4::Label>)> = {
            let editable_cfg = Rc::clone(&editable_cfg);
            let exclude_buffer = exclude_buffer.clone();
            let client = self.client.clone();
            let toast_overlay = toast_overlay.clone();
            let callbacks = Rc::clone(&self.callbacks);
            let prefs = Rc::clone(&self.prefs);
            Rc::new(move |feedback_lbl: Option<gtk4::Label>| {
                let mut cfg = editable_cfg.borrow().clone();
                cfg.roots.clear();
                let raw_excl = exclude_buffer
                    .text(&exclude_buffer.start_iter(), &exclude_buffer.end_iter(), false)
                    .to_string();
                cfg.exclude_patterns = raw_excl
                    .lines()
                    .map(|l| l.trim().to_string())
                    .filter(|l| !l.is_empty())
                    .collect();
                *editable_cfg.borrow_mut() = cfg.clone();

                let client = client.clone();
                let toast_overlay = toast_overlay.clone();
                let callbacks = Rc::clone(&callbacks);
                let l10n = L10n::from_pref(prefs.borrow().language);
                let (tx, rx) = async_channel::bounded::<(Result<(), String>, Option<IndexStatus>)>(1);

                std::thread::spawn(move || {
                    let res = client
                        .update_config(cfg.clone())
                        .or_else(|_| cfg.save(None))
                        .map_err(|e| e.to_string());
                    let st = client.status().ok();
                    let _ = tx.send_blocking((res, st));
                });

                glib::MainContext::default().spawn_local(async move {
                    if let Ok((res, st)) = rx.recv().await {
                        if let Some(st) = st {
                            (callbacks.on_status_updated)(st);
                        }
                        match res {
                            Ok(()) => {
                                let msg = l10n.save_success_msg();
                                if let Some(lbl) = feedback_lbl {
                                    lbl.set_label(msg);
                                }
                                toast_overlay
                                    .add_toast(adw::Toast::builder().title(msg).timeout(2).build());
                            }
                            Err(err) => {
                                let msg = l10n.save_failed_msg(&err);
                                if let Some(lbl) = feedback_lbl {
                                    lbl.set_label(&msg);
                                }
                                toast_overlay
                                    .add_toast(adw::Toast::builder().title(&msg).timeout(3).build());
                            }
                        }
                    }
                });
            })
        };

        // 1. Tiers Tab
        let tiers_page = self.build_tiers_tab(
            l10n,
            Rc::clone(&editable_cfg),
            status.clone(),
            Rc::clone(&save_all),
            toast_overlay.clone(),
        );
        stack.add_titled_with_icon(
            &tiers_page,
            Some("tiers"),
            l10n.tab_tiers(),
            "folder-saved-search-symbolic",
        );

        // 2. Exclusions & FTS Tab
        let exclusions_page = self.build_exclusions_tab(
            l10n,
            Rc::clone(&editable_cfg),
            exclude_buffer.clone(),
            Rc::clone(&save_all),
        );
        stack.add_titled_with_icon(
            &exclusions_page,
            Some("exclusions"),
            l10n.tab_exclusions(),
            "action-unavailable-symbolic",
        );

        // 3. MCP Setup Tab
        let mcp_page = self.build_mcp_tab(l10n, toast_overlay.clone());
        stack.add_titled_with_icon(
            &mcp_page,
            Some("mcp"),
            l10n.tab_mcp(),
            "network-server-symbolic",
        );

        // 4. General / Shortcuts / Language / Daemon Tab
        let general_page = self.build_general_tab(l10n, status, toast_overlay.clone());
        stack.add_titled_with_icon(
            &general_page,
            Some("general"),
            l10n.tab_general(),
            "preferences-system-symbolic",
        );

        // Restore active tab
        let saved_tab = self.active_tab.borrow().clone();
        stack.set_visible_child_name(&saved_tab);
        {
            let active_tab = Rc::clone(&self.active_tab);
            stack.connect_visible_child_name_notify(move |s| {
                if let Some(name) = s.visible_child_name() {
                    *active_tab.borrow_mut() = name.to_string();
                }
            });
        }

        toolbar_view.set_content(Some(&stack));
        toast_overlay.set_child(Some(&toolbar_view));
        self.window.set_content(Some(&toast_overlay));
    }

    fn build_tiers_tab(
        &self,
        l10n: L10n,
        editable_cfg: Rc<RefCell<Config>>,
        status: Option<IndexStatus>,
        save_all: Rc<dyn Fn(Option<gtk4::Label>)>,
        toast_overlay: adw::ToastOverlay,
    ) -> gtk4::ScrolledWindow {
        let scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vscrollbar_policy(gtk4::PolicyType::Automatic)
            .build();

        let container = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
        container.set_margin_start(18);
        container.set_margin_end(18);
        container.set_margin_top(16);
        container.set_margin_bottom(16);

        // Header + Hot/Warm/Cold segmented switcher
        let top_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
        let header_lbl = gtk4::Label::new(Some(l10n.tiers_header()));
        header_lbl.add_css_class("title-4");
        header_lbl.set_hexpand(true);
        header_lbl.set_halign(gtk4::Align::Start);

        let seg_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        seg_box.add_css_class("linked");
        let btn_hot = gtk4::ToggleButton::with_label("Hot");
        let btn_warm = gtk4::ToggleButton::with_label("Warm");
        let btn_cold = gtk4::ToggleButton::with_label("Cold");
        btn_warm.set_group(Some(&btn_hot));
        btn_cold.set_group(Some(&btn_hot));
        seg_box.append(&btn_hot);
        seg_box.append(&btn_warm);
        seg_box.append(&btn_cold);
        top_row.append(&header_lbl);
        top_row.append(&seg_box);
        container.append(&top_row);

        // Role banner
        let banner_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        banner_box.add_css_class("bi-role-banner");
        let role_lbl = gtk4::Label::new(None);
        role_lbl.set_wrap(true);
        role_lbl.set_xalign(0.0);
        role_lbl.add_css_class("caption");
        banner_box.append(&role_lbl);
        container.append(&banner_box);

        // Enable switch
        let enable_row = adw::SwitchRow::new();
        let enable_group = adw::PreferencesGroup::new();
        enable_group.add(&enable_row);
        container.append(&enable_group);

        // Roots header + Add Folder button
        let roots_hdr = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let roots_lbl = gtk4::Label::new(None);
        roots_lbl.set_hexpand(true);
        roots_lbl.set_halign(gtk4::Align::Start);
        roots_lbl.add_css_class("caption-heading");
        roots_lbl.add_css_class("dim-label");
        let add_folder_btn = gtk4::Button::with_label(l10n.add_folder_button());
        roots_hdr.append(&roots_lbl);
        roots_hdr.append(&add_folder_btn);
        container.append(&roots_hdr);

        // Roots list box
        let roots_scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vscrollbar_policy(gtk4::PolicyType::Automatic)
            .min_content_height(110)
            .max_content_height(135)
            .build();
        let roots_list = gtk4::ListBox::new();
        roots_list.set_selection_mode(gtk4::SelectionMode::None);
        roots_list.add_css_class("boxed-list");
        roots_scroll.set_child(Some(&roots_list));
        container.append(&roots_scroll);

        // Policy group
        let policy_group = adw::PreferencesGroup::builder()
            .title(glib::markup_escape_text(l10n.policy_group_title()))
            .build();

        let watch_row = adw::SwitchRow::builder()
            .title(l10n.realtime_watch_toggle())
            .build();
        policy_group.add(&watch_row);

        let sync_modes_list = gtk4::StringList::new(&[
            l10n.sync_mode_label(SyncMode::Incremental),
            l10n.sync_mode_label(SyncMode::PeriodicFull),
        ]);
        let sync_mode_row = adw::ComboRow::builder()
            .title(l10n.sync_mode_field())
            .model(&sync_modes_list)
            .build();
        policy_group.add(&sync_mode_row);

        let interval_labels: Vec<String> = INTERVAL_PRESETS
            .iter()
            .map(|&s| l10n.interval_preset_label(s))
            .collect();
        let interval_refs: Vec<&str> = interval_labels.iter().map(String::as_str).collect();
        let interval_model = gtk4::StringList::new(&interval_refs);
        let interval_row = adw::ComboRow::builder()
            .title(l10n.interval_field())
            .model(&interval_model)
            .build();
        policy_group.add(&interval_row);

        let tier_fts_row = adw::SwitchRow::builder()
            .title(l10n.tier_fts_toggle())
            .build();
        policy_group.add(&tier_fts_row);
        container.append(&policy_group);

        // Live stats line
        let live_stats_lbl = gtk4::Label::new(None);
        live_stats_lbl.set_halign(gtk4::Align::Start);
        live_stats_lbl.add_css_class("caption");
        live_stats_lbl.add_css_class("dim-label");
        container.append(&live_stats_lbl);

        // Bottom actions
        let bottom = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let reindex_tier_btn = gtk4::Button::new();
        let feedback_lbl = gtk4::Label::new(None);
        feedback_lbl.set_hexpand(true);
        feedback_lbl.set_halign(gtk4::Align::Start);
        feedback_lbl.add_css_class("caption");
        feedback_lbl.add_css_class("dim-label");
        let save_btn = gtk4::Button::with_label(l10n.save_apply_all_button());
        save_btn.add_css_class("suggested-action");
        bottom.append(&reindex_tier_btn);
        bottom.append(&feedback_lbl);
        bottom.append(&save_btn);
        container.append(&bottom);

        // Populate current tier state cleanly without recursive signal feedback
        let syncing = Rc::new(Cell::new(false));
        let selected_tier = Rc::clone(&self.selected_tier);

        let refresh_tier_ui: Rc<dyn Fn()> = {
            let editable_cfg = Rc::clone(&editable_cfg);
            let selected_tier = Rc::clone(&selected_tier);
            let syncing = Rc::clone(&syncing);
            let status = status.clone();
            let role_lbl = role_lbl.clone();
            let enable_row = enable_row.clone();
            let roots_lbl = roots_lbl.clone();
            let roots_list = roots_list.clone();
            let watch_row = watch_row.clone();
            let sync_mode_row = sync_mode_row.clone();
            let interval_row = interval_row.clone();
            let tier_fts_row = tier_fts_row.clone();
            let live_stats_lbl = live_stats_lbl.clone();
            let reindex_tier_btn = reindex_tier_btn.clone();

            Rc::new(move || {
                syncing.set(true);
                let tier = selected_tier.get();
                let tc = editable_cfg.borrow().tiers.get(tier).clone();

                role_lbl.set_label(l10n.tier_role_summary(tier));
                enable_row.set_title(&l10n.enable_tier_toggle(tier));
                enable_row.set_active(tc.enabled);
                roots_lbl.set_label(&l10n.tier_roots_header(tier));
                watch_row.set_active(tc.realtime_watch);
                sync_mode_row.set_selected(match tc.sync_mode {
                    SyncMode::Incremental => 0,
                    SyncMode::PeriodicFull => 1,
                });
                let iv_idx = INTERVAL_PRESETS
                    .iter()
                    .position(|&s| s == tc.interval_secs)
                    .unwrap_or(0) as u32;
                interval_row.set_selected(iv_idx);
                tier_fts_row.set_active(tc.index_content);
                reindex_tier_btn.set_label(&l10n.reindex_tier_now_button(tier));

                // Rebuild roots list
                while let Some(ch) = roots_list.first_child() {
                    roots_list.remove(&ch);
                }
                if tc.roots.is_empty() {
                    let row = gtk4::ListBoxRow::new();
                    let lbl = gtk4::Label::new(Some(l10n.empty_roots_hint()));
                    lbl.set_margin_start(12);
                    lbl.set_margin_end(12);
                    lbl.set_margin_top(10);
                    lbl.set_margin_bottom(10);
                    lbl.add_css_class("caption");
                    lbl.add_css_class("dim-label");
                    row.set_child(Some(&lbl));
                    roots_list.append(&row);
                } else {
                    for root in &tc.roots {
                        let root_path = root.clone();
                        let row_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
                        row_box.set_margin_start(10);
                        row_box.set_margin_end(8);
                        row_box.set_margin_top(6);
                        row_box.set_margin_bottom(6);

                        let icon = gtk4::Image::from_icon_name("folder-symbolic");
                        let path_lbl =
                            gtk4::Label::new(Some(&root_path.to_string_lossy()));
                        path_lbl.set_hexpand(true);
                        path_lbl.set_halign(gtk4::Align::Start);
                        path_lbl.add_css_class("monospace");
                        path_lbl.add_css_class("caption");

                        let del_btn = gtk4::Button::from_icon_name("user-trash-symbolic");
                        del_btn.add_css_class("flat");
                        del_btn.add_css_class("destructive-action");

                        {
                            let editable_cfg = Rc::clone(&editable_cfg);
                            let selected_tier = Rc::clone(&selected_tier);
                            let root_to_remove = root_path.clone();
                            let roots_list_ref = roots_list.clone();
                            del_btn.connect_clicked(move |btn| {
                                let t = selected_tier.get();
                                editable_cfg
                                    .borrow_mut()
                                    .tiers
                                    .get_mut(t)
                                    .roots
                                    .retain(|r| r != &root_to_remove);
                                if let Some(parent_row) = btn.ancestor(gtk4::ListBoxRow::static_type()) {
                                    roots_list_ref.remove(&parent_row);
                                }
                            });
                        }

                        row_box.append(&icon);
                        row_box.append(&path_lbl);
                        row_box.append(&del_btn);
                        roots_list.append(&row_box);
                    }
                }

                // Live tier stats
                if let Some(ts) = status
                    .as_ref()
                    .and_then(|s| s.tiers.iter().find(|t| t.tier == tier))
                {
                    let mut line = l10n.tier_live_stats(ts.entries_count, ts.content_indexed_count);
                    if let Some(last) = ts.last_scan_at {
                        line.push_str("  ·  ");
                        line.push_str(&l10n.last_scan_label(&l10n.relative_time(last)));
                    }
                    live_stats_lbl.set_label(&line);
                    live_stats_lbl.set_visible(true);
                } else {
                    live_stats_lbl.set_visible(false);
                }

                syncing.set(false);
            })
        };

        // Wire tier switcher buttons
        match selected_tier.get() {
            IndexTier::Hot => btn_hot.set_active(true),
            IndexTier::Warm => btn_warm.set_active(true),
            IndexTier::Cold => btn_cold.set_active(true),
        }
        for (tier, btn) in [
            (IndexTier::Hot, &btn_hot),
            (IndexTier::Warm, &btn_warm),
            (IndexTier::Cold, &btn_cold),
        ] {
            let selected_tier = Rc::clone(&selected_tier);
            let refresh = Rc::clone(&refresh_tier_ui);
            btn.connect_toggled(move |b| {
                if b.is_active() {
                    selected_tier.set(tier);
                    refresh();
                }
            });
        }

        // Wire policy editors
        {
            let editable_cfg = Rc::clone(&editable_cfg);
            let selected_tier = Rc::clone(&selected_tier);
            let syncing = Rc::clone(&syncing);
            enable_row.connect_active_notify(move |r| {
                if !syncing.get() {
                    editable_cfg
                        .borrow_mut()
                        .tiers
                        .get_mut(selected_tier.get())
                        .enabled = r.is_active();
                }
            });
        }
        {
            let editable_cfg = Rc::clone(&editable_cfg);
            let selected_tier = Rc::clone(&selected_tier);
            let syncing = Rc::clone(&syncing);
            watch_row.connect_active_notify(move |r| {
                if !syncing.get() {
                    editable_cfg
                        .borrow_mut()
                        .tiers
                        .get_mut(selected_tier.get())
                        .realtime_watch = r.is_active();
                }
            });
        }
        {
            let editable_cfg = Rc::clone(&editable_cfg);
            let selected_tier = Rc::clone(&selected_tier);
            let syncing = Rc::clone(&syncing);
            sync_mode_row.connect_selected_notify(move |r| {
                if !syncing.get() {
                    editable_cfg
                        .borrow_mut()
                        .tiers
                        .get_mut(selected_tier.get())
                        .sync_mode = if r.selected() == 1 {
                        SyncMode::PeriodicFull
                    } else {
                        SyncMode::Incremental
                    };
                }
            });
        }
        {
            let editable_cfg = Rc::clone(&editable_cfg);
            let selected_tier = Rc::clone(&selected_tier);
            let syncing = Rc::clone(&syncing);
            interval_row.connect_selected_notify(move |r| {
                if !syncing.get() {
                    let idx = r.selected() as usize;
                    if let Some(&secs) = INTERVAL_PRESETS.get(idx) {
                        editable_cfg
                            .borrow_mut()
                            .tiers
                            .get_mut(selected_tier.get())
                            .interval_secs = secs;
                    }
                }
            });
        }
        {
            let editable_cfg = Rc::clone(&editable_cfg);
            let selected_tier = Rc::clone(&selected_tier);
            let syncing = Rc::clone(&syncing);
            tier_fts_row.connect_active_notify(move |r| {
                if !syncing.get() {
                    editable_cfg
                        .borrow_mut()
                        .tiers
                        .get_mut(selected_tier.get())
                        .index_content = r.is_active();
                }
            });
        }

        // Add Folder dialog (native GTK4 FileDialog)
        {
            let win = self.window.clone();
            let editable_cfg = Rc::clone(&editable_cfg);
            let selected_tier = Rc::clone(&selected_tier);
            let refresh = Rc::clone(&refresh_tier_ui);
            add_folder_btn.connect_clicked(move |_| {
                let dialog = gtk4::FileDialog::builder()
                    .title(l10n.add_folder_button())
                    .modal(true)
                    .build();
                let editable_cfg = Rc::clone(&editable_cfg);
                let selected_tier = Rc::clone(&selected_tier);
                let refresh = Rc::clone(&refresh);
                dialog.select_folder(Some(&win), gio::Cancellable::NONE, move |res| {
                    if let Ok(file) = res {
                        if let Some(path) = file.path() {
                            let t = selected_tier.get();
                            {
                                let mut cfg_guard = editable_cfg.borrow_mut();
                                let roots = &mut cfg_guard.tiers.get_mut(t).roots;
                                if !roots.contains(&path) {
                                    roots.push(path);
                                }
                            }
                            refresh();
                        }
                    }
                });
            });
        }

        // Reindex current tier now
        {
            let client = self.client.clone();
            let editable_cfg = Rc::clone(&editable_cfg);
            let selected_tier = Rc::clone(&selected_tier);
            let toast_overlay = toast_overlay.clone();
            reindex_tier_btn.connect_clicked(move |_| {
                let tier = selected_tier.get();
                let full = editable_cfg.borrow().tiers.get(tier).sync_mode == SyncMode::PeriodicFull;
                let client = client.clone();
                let toast_overlay = toast_overlay.clone();
                let (tx, rx) = async_channel::bounded::<Result<(), String>>(1);
                std::thread::spawn(move || {
                    let res = client.reindex(Some(tier), full).map_err(|e| e.to_string());
                    let _ = tx.send_blocking(res);
                });
                glib::MainContext::default().spawn_local(async move {
                    if let Ok(res) = rx.recv().await {
                        let msg = match res {
                            Ok(()) => l10n.toast_reindex_tier_started(tier),
                            Err(e) => e,
                        };
                        toast_overlay
                            .add_toast(adw::Toast::builder().title(&msg).timeout(2).build());
                    }
                });
            });
        }

        // Save button
        {
            let save_all = Rc::clone(&save_all);
            let feedback_lbl = feedback_lbl.clone();
            save_btn.connect_clicked(move |_| {
                save_all(Some(feedback_lbl.clone()));
            });
        }

        refresh_tier_ui();
        scroll.set_child(Some(&container));
        scroll
    }

    fn build_exclusions_tab(
        &self,
        l10n: L10n,
        editable_cfg: Rc<RefCell<Config>>,
        exclude_buffer: gtk4::TextBuffer,
        save_all: Rc<dyn Fn(Option<gtk4::Label>)>,
    ) -> gtk4::Box {
        let container = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
        container.set_margin_start(18);
        container.set_margin_end(18);
        container.set_margin_top(16);
        container.set_margin_bottom(16);

        let title = gtk4::Label::new(Some(l10n.exclusions_header()));
        title.add_css_class("title-4");
        title.set_halign(gtk4::Align::Start);
        container.append(&title);

        let group = adw::PreferencesGroup::new();
        let global_fts = adw::SwitchRow::builder()
            .title(l10n.global_fts_toggle())
            .active(editable_cfg.borrow().index_content)
            .build();
        group.add(&global_fts);
        container.append(&group);

        // Max plain text KB slider
        let kb_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
        let kb_lbl = gtk4::Label::new(Some(l10n.max_text_size_label()));
        kb_lbl.set_width_chars(30);
        kb_lbl.set_xalign(0.0);
        let kb_scale = gtk4::Scale::with_range(gtk4::Orientation::Horizontal, 64.0, 4096.0, 64.0);
        kb_scale.set_hexpand(true);
        let init_kb = (editable_cfg.borrow().max_content_bytes / 1024).clamp(64, 4096) as f64;
        kb_scale.set_value(init_kb);
        let kb_val = gtk4::Label::new(Some(&format!("{} KB", init_kb as u64)));
        kb_val.add_css_class("monospace");
        kb_val.set_width_chars(8);
        kb_row.append(&kb_lbl);
        kb_row.append(&kb_scale);
        kb_row.append(&kb_val);
        container.append(&kb_row);

        // Max document MB slider
        let mb_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
        let mb_lbl = gtk4::Label::new(Some(l10n.max_doc_size_label()));
        mb_lbl.set_width_chars(30);
        mb_lbl.set_xalign(0.0);
        let mb_scale = gtk4::Scale::with_range(gtk4::Orientation::Horizontal, 5.0, 100.0, 5.0);
        mb_scale.set_hexpand(true);
        let init_mb = (editable_cfg.borrow().max_document_bytes / (1024 * 1024)).clamp(5, 100) as f64;
        mb_scale.set_value(init_mb);
        let mb_val = gtk4::Label::new(Some(&format!("{} MB", init_mb as u64)));
        mb_val.add_css_class("monospace");
        mb_val.set_width_chars(8);
        mb_row.append(&mb_lbl);
        mb_row.append(&mb_scale);
        mb_row.append(&mb_val);
        container.append(&mb_row);

        // Wire global FTS & sliders
        {
            let editable_cfg = Rc::clone(&editable_cfg);
            let kb_row = kb_row.clone();
            let mb_row = mb_row.clone();
            let init_on = editable_cfg.borrow().index_content;
            kb_row.set_sensitive(init_on);
            mb_row.set_sensitive(init_on);
            global_fts.connect_active_notify(move |r| {
                let on = r.is_active();
                editable_cfg.borrow_mut().index_content = on;
                kb_row.set_sensitive(on);
                mb_row.set_sensitive(on);
            });
        }
        {
            let editable_cfg = Rc::clone(&editable_cfg);
            let kb_val = kb_val.clone();
            kb_scale.connect_value_changed(move |s| {
                let v = (s.value().round() as u64).max(64);
                kb_val.set_label(&format!("{v} KB"));
                editable_cfg.borrow_mut().max_content_bytes = v * 1024;
            });
        }
        {
            let editable_cfg = Rc::clone(&editable_cfg);
            let mb_val = mb_val.clone();
            mb_scale.connect_value_changed(move |s| {
                let v = (s.value().round() as u64).max(5);
                mb_val.set_label(&format!("{v} MB"));
                editable_cfg.borrow_mut().max_document_bytes = v * 1024 * 1024;
            });
        }

        let excl_lbl = gtk4::Label::new(Some(l10n.exclude_patterns_label()));
        excl_lbl.set_halign(gtk4::Align::Start);
        excl_lbl.add_css_class("caption-heading");
        excl_lbl.add_css_class("dim-label");
        container.append(&excl_lbl);

        let excl_scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Automatic)
            .vscrollbar_policy(gtk4::PolicyType::Automatic)
            .vexpand(true)
            .build();
        excl_scroll.add_css_class("bi-preview-box");
        let excl_view = gtk4::TextView::with_buffer(&exclude_buffer);
        excl_view.set_monospace(true);
        excl_view.set_top_margin(8);
        excl_view.set_bottom_margin(8);
        excl_view.set_left_margin(10);
        excl_view.set_right_margin(10);
        excl_scroll.set_child(Some(&excl_view));
        container.append(&excl_scroll);

        let bottom = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let feedback = gtk4::Label::new(None);
        feedback.set_hexpand(true);
        feedback.set_halign(gtk4::Align::Start);
        feedback.add_css_class("caption");
        feedback.add_css_class("dim-label");
        let save_btn = gtk4::Button::with_label(l10n.save_reindex_button());
        save_btn.add_css_class("suggested-action");
        {
            let save_all = Rc::clone(&save_all);
            let feedback = feedback.clone();
            save_btn.connect_clicked(move |_| {
                save_all(Some(feedback.clone()));
            });
        }
        bottom.append(&feedback);
        bottom.append(&save_btn);
        container.append(&bottom);

        container
    }

    fn build_mcp_tab(&self, l10n: L10n, toast_overlay: adw::ToastOverlay) -> gtk4::ScrolledWindow {
        let scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vscrollbar_policy(gtk4::PolicyType::Automatic)
            .build();

        let container = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
        container.set_margin_start(18);
        container.set_margin_end(18);
        container.set_margin_top(16);
        container.set_margin_bottom(16);

        let title = gtk4::Label::new(Some(l10n.mcp_header()));
        title.add_css_class("title-4");
        title.set_halign(gtk4::Align::Start);
        container.append(&title);

        let desc = gtk4::Label::new(Some(l10n.mcp_description()));
        desc.set_wrap(true);
        desc.set_xalign(0.0);
        desc.add_css_class("dim-label");
        container.append(&desc);

        let snippet = mcp_config_json();
        let code_scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Automatic)
            .vscrollbar_policy(gtk4::PolicyType::Automatic)
            .min_content_height(135)
            .build();
        code_scroll.add_css_class("bi-preview-box");
        let code_view = gtk4::TextView::new();
        code_view.set_editable(false);
        code_view.set_monospace(true);
        code_view.set_top_margin(10);
        code_view.set_bottom_margin(10);
        code_view.set_left_margin(10);
        code_view.set_right_margin(10);
        code_view.buffer().set_text(&snippet);
        code_scroll.set_child(Some(&code_view));
        container.append(&code_scroll);

        let copy_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
        let copy_btn = gtk4::Button::with_label(l10n.copy_json_button());
        copy_btn.add_css_class("suggested-action");
        let copied_lbl = gtk4::Label::new(None);
        copied_lbl.add_css_class("caption");
        copied_lbl.add_css_class("success");
        {
            let snippet_copy = snippet.clone();
            let copied_lbl = copied_lbl.clone();
            let toast_overlay = toast_overlay.clone();
            copy_btn.connect_clicked(move |_| {
                if let Some(display) = gdk::Display::default() {
                    display.clipboard().set_text(&snippet_copy);
                    copied_lbl.set_label(l10n.copied_feedback());
                    toast_overlay.add_toast(
                        adw::Toast::builder()
                            .title(l10n.toast_mcp_copied())
                            .timeout(2)
                            .build(),
                    );
                }
            });
        }
        copy_row.append(&copy_btn);
        copy_row.append(&copied_lbl);
        container.append(&copy_row);

        container.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));

        let tools_hdr = gtk4::Label::new(Some(l10n.mcp_tools_header()));
        tools_hdr.set_halign(gtk4::Align::Start);
        tools_hdr.add_css_class("heading");
        container.append(&tools_hdr);

        let grid = gtk4::Grid::new();
        grid.set_row_spacing(8);
        grid.set_column_spacing(8);
        grid.set_column_homogeneous(true);

        let tool_names = [
            "search_files",
            "get_document_text",
            "recent_changes",
            "open_file",
            "reveal_in_finder",
            "open_in_terminal",
            "get_file_info",
            "index_status",
            "reindex_path",
        ];

        for (i, name) in tool_names.iter().enumerate() {
            let chip = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
            chip.add_css_class("bi-tool-chip");
            let n = gtk4::Label::new(Some(name));
            n.set_halign(gtk4::Align::Start);
            n.add_css_class("monospace");
            n.add_css_class("caption-heading");
            let d = gtk4::Label::new(Some(l10n.mcp_tool_desc(name)));
            d.set_halign(gtk4::Align::Start);
            d.set_wrap(true);
            d.add_css_class("caption");
            d.add_css_class("dim-label");
            chip.append(&n);
            chip.append(&d);
            grid.attach(&chip, (i % 2) as i32, (i / 2) as i32, 1, 1);
        }
        container.append(&grid);

        scroll.set_child(Some(&container));
        scroll
    }

    fn build_general_tab(
        &self,
        l10n: L10n,
        status: Option<IndexStatus>,
        toast_overlay: adw::ToastOverlay,
    ) -> gtk4::ScrolledWindow {
        let scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vscrollbar_policy(gtk4::PolicyType::Automatic)
            .build();

        let container = gtk4::Box::new(gtk4::Orientation::Vertical, 14);
        container.set_margin_start(18);
        container.set_margin_end(18);
        container.set_margin_top(16);
        container.set_margin_bottom(16);

        // 1. Global Shortcut Recorder (GNOME gsettings)
        let sc_title = gtk4::Label::new(Some(l10n.shortcut_section_header()));
        sc_title.add_css_class("title-4");
        sc_title.set_halign(gtk4::Align::Start);
        container.append(&sc_title);

        let sc_hint = gtk4::Label::new(Some(l10n.shortcut_click_hint()));
        sc_hint.set_wrap(true);
        sc_hint.set_xalign(0.0);
        sc_hint.add_css_class("caption");
        sc_hint.add_css_class("dim-label");
        container.append(&sc_hint);

        let recording = Rc::new(Cell::new(false));
        let current_sc = self.prefs.borrow().shortcut.clone();

        let recorder_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let recorder_btn =
            gtk4::Button::with_label(&format_accelerator_display(&current_sc));
        recorder_btn.set_size_request(240, -1);
        recorder_btn.add_css_class("monospace");
        let change_btn = gtk4::Button::with_label(l10n.shortcut_change_button());
        let reset_btn = gtk4::Button::with_label(l10n.shortcut_reset_button());
        recorder_row.append(&recorder_btn);
        recorder_row.append(&change_btn);
        recorder_row.append(&reset_btn);
        container.append(&recorder_row);

        let sc_feedback = gtk4::Label::new(None);
        sc_feedback.set_halign(gtk4::Align::Start);
        sc_feedback.set_wrap(true);
        sc_feedback.add_css_class("caption");
        sc_feedback.add_css_class("dim-label");

        let apply_binding: Rc<dyn Fn(&str)> = {
            let prefs = Rc::clone(&self.prefs);
            let callbacks = Rc::clone(&self.callbacks);
            let recorder_btn = recorder_btn.clone();
            let change_btn = change_btn.clone();
            let sc_feedback = sc_feedback.clone();
            let recording = Rc::clone(&recording);
            Rc::new(move |accel: &str| {
                recording.set(false);
                change_btn.set_label(l10n.shortcut_change_button());
                let disp = format_accelerator_display(accel);
                recorder_btn.set_label(&disp);
                recorder_btn.remove_css_class("suggested-action");

                {
                    let mut p = prefs.borrow_mut();
                    p.shortcut = accel.to_string();
                    p.save();
                }
                (callbacks.on_shortcut_changed)(accel.to_string());

                match apply_gnome_shortcut(accel) {
                    Ok(true) => sc_feedback.set_label(&l10n.shortcut_saved(&disp)),
                    Ok(false) => sc_feedback.set_label(&l10n.shortcut_non_gnome_hint(&disp)),
                    Err(err) => sc_feedback.set_label(&err),
                }
            })
        };

        // Presets row
        let presets_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        let presets_lbl = gtk4::Label::new(Some(l10n.shortcut_presets_label()));
        presets_lbl.add_css_class("caption");
        presets_lbl.add_css_class("dim-label");
        presets_row.append(&presets_lbl);
        for (accel, display) in QUICK_PRESETS {
            let btn = gtk4::Button::with_label(display);
            btn.add_css_class("bi-action-btn");
            let apply = Rc::clone(&apply_binding);
            btn.connect_clicked(move |_| apply(accel));
            presets_row.append(&btn);
        }
        container.append(&presets_row);
        container.append(&sc_feedback);

        // Toggle recording mode
        let toggle_recording: Rc<dyn Fn()> = {
            let recording = Rc::clone(&recording);
            let prefs = Rc::clone(&self.prefs);
            let recorder_btn = recorder_btn.clone();
            let change_btn = change_btn.clone();
            let sc_feedback = sc_feedback.clone();
            Rc::new(move || {
                if recording.get() {
                    recording.set(false);
                    let cur = format_accelerator_display(&prefs.borrow().shortcut);
                    recorder_btn.set_label(&cur);
                    recorder_btn.remove_css_class("suggested-action");
                    change_btn.set_label(l10n.shortcut_change_button());
                } else {
                    recording.set(true);
                    recorder_btn.set_label(l10n.shortcut_recording_prompt());
                    recorder_btn.add_css_class("suggested-action");
                    change_btn.set_label(l10n.hint_close());
                    sc_feedback.set_label("");
                    recorder_btn.grab_focus();
                }
            })
        };
        {
            let toggle = Rc::clone(&toggle_recording);
            recorder_btn.connect_clicked(move |_| toggle());
        }
        {
            let toggle = Rc::clone(&toggle_recording);
            change_btn.connect_clicked(move |_| toggle());
        }
        {
            let apply = Rc::clone(&apply_binding);
            reset_btn.connect_clicked(move |_| apply("<Alt>space"));
        }

        // Capture key combo while recording
        let rec_key_ctrl = gtk4::EventControllerKey::new();
        rec_key_ctrl.set_propagation_phase(gtk4::PropagationPhase::Capture);
        {
            let recording = Rc::clone(&recording);
            let apply = Rc::clone(&apply_binding);
            let toggle = Rc::clone(&toggle_recording);
            let sc_feedback = sc_feedback.clone();
            rec_key_ctrl.connect_key_pressed(move |_, keyval, _, state| {
                if !recording.get() {
                    return glib::Propagation::Proceed;
                }
                if keyval == gdk::Key::Escape
                    && !state.intersects(
                        gdk::ModifierType::CONTROL_MASK
                            | gdk::ModifierType::ALT_MASK
                            | gdk::ModifierType::SUPER_MASK,
                    )
                {
                    toggle();
                    return glib::Propagation::Stop;
                }
                match key_event_to_accelerator(keyval, state) {
                    Some(accel) => {
                        apply(&accel);
                        glib::Propagation::Stop
                    }
                    None => {
                        if !matches!(
                            keyval,
                            gdk::Key::Shift_L
                                | gdk::Key::Shift_R
                                | gdk::Key::Control_L
                                | gdk::Key::Control_R
                                | gdk::Key::Alt_L
                                | gdk::Key::Alt_R
                                | gdk::Key::Super_L
                                | gdk::Key::Super_R
                        ) {
                            sc_feedback.set_label(l10n.shortcut_modifier_required());
                        }
                        glib::Propagation::Stop
                    }
                }
            });
        }
        recorder_btn.add_controller(rec_key_ctrl);

        container.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));

        // 2. Language Selector
        let lang_group = adw::PreferencesGroup::builder()
            .title(l10n.language_section_header())
            .build();
        let lang_labels: Vec<&str> = AppLanguage::ALL
            .iter()
            .map(|&l| l10n.lang_display_name(l))
            .collect();
        let lang_model = gtk4::StringList::new(&lang_labels);
        let lang_row = adw::ComboRow::builder()
            .title(l10n.language_picker_label())
            .model(&lang_model)
            .selected(self.prefs.borrow().language.index())
            .build();
        {
            let prefs = Rc::clone(&self.prefs);
            let callbacks = Rc::clone(&self.callbacks);
            let this = self.clone();
            lang_row.connect_selected_notify(move |row| {
                let new_lang = AppLanguage::from_index(row.selected());
                if prefs.borrow().language == new_lang {
                    return;
                }
                {
                    let mut p = prefs.borrow_mut();
                    p.language = new_lang;
                    p.save();
                }
                (callbacks.on_language_changed)(new_lang);
                this.load_and_rebuild();
            });
        }
        lang_group.add(&lang_row);
        container.append(&lang_group);

        container.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));

        // 3. Background Daemon (systemd --user) & Desktop Autostart
        let daemon_group = adw::PreferencesGroup::builder()
            .title(glib::markup_escape_text(l10n.daemon_section_header()))
            .build();

        let systemd_row = adw::SwitchRow::builder()
            .title(glib::markup_escape_text(l10n.systemd_toggle()))
            .build();
        systemd_row.set_active(is_systemd_service_installed());
        let agent_feedback = gtk4::Label::new(None);
        agent_feedback.set_halign(gtk4::Align::Start);
        agent_feedback.set_wrap(true);
        agent_feedback.add_css_class("caption");
        agent_feedback.add_css_class("dim-label");

        {
            let agent_feedback = agent_feedback.clone();
            let toast_overlay = toast_overlay.clone();
            systemd_row.connect_active_notify(move |row| {
                let enabled = row.is_active();
                let msg = set_systemd_service(enabled);
                agent_feedback.set_label(&msg);
                toast_overlay.add_toast(adw::Toast::builder().title(&msg).timeout(2).build());
            });
        }
        daemon_group.add(&systemd_row);

        let autostart_row = adw::SwitchRow::builder()
            .title(glib::markup_escape_text(l10n.desktop_autostart_toggle()))
            .active(is_desktop_autostart_enabled())
            .build();
        {
            let toast_overlay = toast_overlay.clone();
            autostart_row.connect_active_notify(move |row| {
                if let Err(e) = set_desktop_autostart(row.is_active()) {
                    toast_overlay.add_toast(
                        adw::Toast::builder()
                            .title(&e.to_string())
                            .timeout(3)
                            .build(),
                    );
                }
            });
        }
        daemon_group.add(&autostart_row);
        container.append(&daemon_group);
        container.append(&agent_feedback);

        // Daemon status details
        if let Some(st) = status {
            let info_group = adw::PreferencesGroup::builder()
                .title(l10n.daemon_info_box())
                .build();

            let add_info_row = |title: &str, subtitle: &str| {
                let r = adw::ActionRow::builder()
                    .title(title)
                    .subtitle(subtitle)
                    .use_markup(false)
                    .subtitle_selectable(true)
                    .build();
                info_group.add(&r);
            };

            add_info_row(
                l10n.info_status(),
                if st.daemon_running {
                    l10n.info_running()
                } else {
                    l10n.info_stopped()
                },
            );
            add_info_row(
                l10n.info_db(),
                &format!("{} ({})", st.db_path, format_bytes(st.db_size_bytes)),
            );
            add_info_row(l10n.info_socket(), &st.socket_path);
            add_info_row(l10n.info_config(), &st.config_path);
            add_info_row(
                l10n.info_totals(),
                &l10n.info_totals_detail(
                    st.total_entries,
                    st.total_files,
                    st.total_dirs,
                    st.content_indexed_files,
                ),
            );
            container.append(&info_group);

            let btn_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
            let reindex_all_btn = gtk4::Button::with_label(l10n.reindex_all_button());
            let open_dir_btn = gtk4::Button::with_label(l10n.open_data_folder_button());

            {
                let client = self.client.clone();
                let toast_overlay = toast_overlay.clone();
                reindex_all_btn.connect_clicked(move |_| {
                    let client = client.clone();
                    let toast_overlay = toast_overlay.clone();
                    let (tx, rx) = async_channel::bounded::<Result<(), String>>(1);
                    std::thread::spawn(move || {
                        let res = client.reindex(None, false).map_err(|e| e.to_string());
                        let _ = tx.send_blocking(res);
                    });
                    glib::MainContext::default().spawn_local(async move {
                        if let Ok(res) = rx.recv().await {
                            let msg = match res {
                                Ok(()) => l10n.toast_reindex_all_started().to_string(),
                                Err(e) => e,
                            };
                            toast_overlay
                                .add_toast(adw::Toast::builder().title(&msg).timeout(2).build());
                        }
                    });
                });
            }
            {
                let db_dir = PathBuf::from(&st.db_path)
                    .parent()
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_else(|| st.db_path.clone());
                open_dir_btn.connect_clicked(move |_| {
                    let _ = actions::open_file(&db_dir, None);
                });
            }

            btn_row.append(&reindex_all_btn);
            btn_row.append(&open_dir_btn);
            container.append(&btn_row);
        }

        scroll.set_child(Some(&container));
        scroll
    }
}
