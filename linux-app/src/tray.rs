use crate::l10n::{L10n, format_number, tier_label, tier_short_badge};
use crate::shortcut::format_accelerator_display;
use crate::ui_prefs::AppLanguage;
use async_channel::Sender;
use betterindex::models::{ChangeEvent, IndexStatus, IndexTier};
use ksni::menu::{StandardItem, SubMenu};
use ksni::{Handle, MenuItem, Tray, TrayService};

#[derive(Debug, Clone)]
pub enum TrayCommand {
    OpenLauncherAll,
    OpenLauncherTier(IndexTier),
    OpenLauncherRecent,
    OpenSettings,
    ReindexAll,
    CopyMcpConfig,
    RevealPath(String),
    Quit,
}

pub struct BetterIndexTray {
    tx: Sender<TrayCommand>,
    pub lang: AppLanguage,
    pub shortcut: String,
    pub status: Option<IndexStatus>,
    pub recent: Vec<ChangeEvent>,
    pub daemon_connected: bool,
}

impl BetterIndexTray {
    fn l10n(&self) -> L10n {
        L10n::from_pref(self.lang)
    }
}

impl Tray for BetterIndexTray {
    fn id(&self) -> String {
        "com.betterindex.app".to_string()
    }

    fn icon_name(&self) -> String {
        // Prefer installed custom vector icon; desktop theme falls back cleanly to system search icon
        "system-search-symbolic".to_string()
    }

    fn title(&self) -> String {
        "BetterIndex".to_string()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        let l10n = self.l10n();
        let desc = if !self.daemon_connected {
            l10n.daemon_offline_short().to_string()
        } else if let Some(ref st) = self.status {
            if st.indexing {
                l10n.indexing_count_summary(st.current_scan_scanned)
            } else {
                l10n.indexed_active_summary(st.total_entries)
            }
        } else {
            l10n.connected_short().to_string()
        };

        ksni::ToolTip {
            icon_name: "system-search-symbolic".to_string(),
            icon_pixmap: Vec::new(),
            title: "BetterIndex".to_string(),
            description: desc,
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        let _ = self.tx.send_blocking(TrayCommand::OpenLauncherAll);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let l10n = self.l10n();
        let shortcut_disp = format_accelerator_display(&self.shortcut);

        let status_label = if !self.daemon_connected {
            format!("● {}", l10n.daemon_offline_short())
        } else if let Some(ref st) = self.status {
            if st.indexing {
                format!("● {}", l10n.indexing_count_summary(st.current_scan_scanned))
            } else {
                format!("● {}", l10n.indexed_active_summary(st.total_entries))
            }
        } else {
            format!("● {}", l10n.connected_short())
        };

        let mut items: Vec<MenuItem<Self>> = vec![
            StandardItem {
                label: status_label,
                enabled: false,
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: format!("{}  ({shortcut_disp})", l10n.menu_quick_search()),
                icon_name: "system-search-symbolic".to_string(),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.tx.send_blocking(TrayCommand::OpenLauncherAll);
                }),
                ..Default::default()
            }
            .into(),
        ];

        // Hot / Warm / Cold submenu with live counts
        let mut tier_items: Vec<MenuItem<Self>> = Vec::new();
        for tier in IndexTier::ALL {
            let count_str = self
                .status
                .as_ref()
                .and_then(|st| st.tiers.iter().find(|t| t.tier == tier))
                .map(|ts| {
                    if ts.enabled {
                        format_number(ts.entries_count)
                    } else {
                        l10n.disabled_label().to_string()
                    }
                })
                .unwrap_or_else(|| "0".to_string());

            tier_items.push(
                StandardItem {
                    label: format!("{} — {}", tier_label(tier), count_str),
                    activate: Box::new(move |this: &mut Self| {
                        let _ = this.tx.send_blocking(TrayCommand::OpenLauncherTier(tier));
                    }),
                    ..Default::default()
                }
                .into(),
            );
        }
        items.push(
            SubMenu {
                label: l10n.menu_tiers_submenu().to_string(),
                submenu: tier_items,
                ..Default::default()
            }
            .into(),
        );

        // Recent live changes submenu
        let mut recent_items: Vec<MenuItem<Self>> = vec![
            StandardItem {
                label: format!("{}...", l10n.menu_recent_changes()),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.tx.send_blocking(TrayCommand::OpenLauncherRecent);
                }),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
        ];

        if self.recent.is_empty() {
            recent_items.push(
                StandardItem {
                    label: l10n.menu_no_recent().to_string(),
                    enabled: false,
                    ..Default::default()
                }
                .into(),
            );
        } else {
            for ev in self.recent.iter().take(6) {
                let path = ev.path.clone();
                let label = format!(
                    "[{}|{}] {} ({})",
                    l10n.change_badge(ev.event_type),
                    tier_short_badge(ev.tier),
                    ev.name,
                    l10n.relative_time(ev.timestamp),
                );
                recent_items.push(
                    StandardItem {
                        label,
                        activate: Box::new(move |this: &mut Self| {
                            let _ = this.tx.send_blocking(TrayCommand::RevealPath(path.clone()));
                        }),
                        ..Default::default()
                    }
                    .into(),
                );
            }
        }

        items.push(
            SubMenu {
                label: l10n.menu_recent_changes().to_string(),
                submenu: recent_items,
                ..Default::default()
            }
            .into(),
        );

        items.push(MenuItem::Separator);

        items.push(
            StandardItem {
                label: l10n.menu_reindex_all().to_string(),
                icon_name: "view-refresh-symbolic".to_string(),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.tx.send_blocking(TrayCommand::ReindexAll);
                }),
                ..Default::default()
            }
            .into(),
        );

        items.push(
            StandardItem {
                label: l10n.menu_copy_mcp().to_string(),
                icon_name: "edit-copy-symbolic".to_string(),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.tx.send_blocking(TrayCommand::CopyMcpConfig);
                }),
                ..Default::default()
            }
            .into(),
        );

        items.push(
            StandardItem {
                label: l10n.menu_open_settings().to_string(),
                icon_name: "preferences-system-symbolic".to_string(),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.tx.send_blocking(TrayCommand::OpenSettings);
                }),
                ..Default::default()
            }
            .into(),
        );

        items.push(MenuItem::Separator);

        items.push(
            StandardItem {
                label: l10n.menu_quit().to_string(),
                icon_name: "application-exit-symbolic".to_string(),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.tx.send_blocking(TrayCommand::Quit);
                }),
                ..Default::default()
            }
            .into(),
        );

        items
    }
}

pub fn spawn_tray(
    tx: Sender<TrayCommand>,
    lang: AppLanguage,
    shortcut: String,
) -> Option<Handle<BetterIndexTray>> {
    // Only spawn StatusNotifierItem when a session D-Bus address is present
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
        return None;
    }

    let tray = BetterIndexTray {
        tx,
        lang,
        shortcut,
        status: None,
        recent: Vec::new(),
        daemon_connected: false,
    };

    let service = TrayService::new(tray);
    let handle = service.handle();
    service.spawn();
    Some(handle)
}
