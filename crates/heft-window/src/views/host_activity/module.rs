use egui::{Id, Rect, ScrollArea, Ui, UiBuilder, Vec2};
use heft_ui::{IconKind, NavItem, PillStyle, Theme, pill_button, sidebar_nav_row, tr};

const SIDEBAR_WIDTH: f32 = 148.0;
const SIDEBAR_GAP: f32 = 12.0;
const NARROWEST_WITH_SIDEBAR: f32 = 760.0;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(in crate::views) enum Module {
    #[default]
    Dashboard,
    Cpu,
    Gpu,
    Memory,
    Disk,
    Sensors,
    Network,
    Battery,
    Bluetooth,
    Clock,
    Remote,
}

impl Module {
    const ALL: [Self; 11] = [
        Self::Dashboard,
        Self::Cpu,
        Self::Gpu,
        Self::Memory,
        Self::Disk,
        Self::Sensors,
        Self::Network,
        Self::Battery,
        Self::Bluetooth,
        Self::Clock,
        Self::Remote,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Dashboard => tr!(dashboard),
            Self::Cpu => tr!(cpu),
            Self::Gpu => tr!(activity_gpu),
            Self::Memory => tr!(module_ram),
            Self::Disk => tr!(module_disk),
            Self::Sensors => tr!(activity_sensors),
            Self::Network => tr!(network),
            Self::Battery => tr!(activity_battery),
            Self::Bluetooth => tr!(module_bluetooth),
            Self::Clock => tr!(module_clock),
            Self::Remote => tr!(module_remote),
        }
    }

    fn icon(self) -> IconKind {
        match self {
            Self::Dashboard => IconKind::Activity,
            Self::Cpu => IconKind::Cpu,
            Self::Gpu => IconKind::Palette,
            Self::Memory => IconKind::Memory,
            Self::Disk => IconKind::Disk,
            Self::Sensors => IconKind::Thermometer,
            Self::Network => IconKind::Network,
            Self::Battery => IconKind::Pulse,
            Self::Bluetooth => IconKind::Swap,
            Self::Clock => IconKind::Clock,
            Self::Remote => IconKind::HostRemote,
        }
    }
}

pub(in crate::views) fn navigate_modules(ui: &mut Ui, theme: &Theme) -> (Module, Rect) {
    let key = Id::unique("host_activity_module");
    let mut chosen = ui.data(|data| data.get_temp(key)).unwrap_or_default();
    let area = ui.available_rect_before_wrap();
    let content = if area.width() >= NARROWEST_WITH_SIDEBAR {
        let sidebar = area.with_max_x(area.left() + SIDEBAR_WIDTH);
        ui.scope_builder(UiBuilder::new().max_rect(sidebar), |ui| {
            sidebar_rows(ui, &mut chosen, theme);
        });
        area.with_min_x(sidebar.right() + SIDEBAR_GAP)
    } else {
        ui.horizontal_wrapped(|ui| {
            for module in Module::ALL {
                let id = key.with(module);
                let active = module == chosen;
                let style = PillStyle::Subtle;
                if pill_button(ui, id, module.label(), active, style, theme).clicked() {
                    chosen = module;
                }
            }
        });
        ui.add_space(8.0);
        ui.available_rect_before_wrap()
    };
    ui.data_mut(|data| data.insert_temp(key, chosen));
    (chosen, content)
}

fn sidebar_rows(ui: &mut Ui, chosen: &mut Module, theme: &Theme) {
    ScrollArea::vertical()
        .id_salt("host_activity_modules")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(0.0, 3.0);
            for module in Module::ALL {
                let item = NavItem {
                    kind: module.icon(),
                    label: module.label(),
                    trailing: None,
                    active: module == *chosen,
                    indent: 0.0,
                };
                let id = ui.scope_id().with(module);
                if sidebar_nav_row(ui, id, item, theme).clicked() {
                    *chosen = module;
                }
                if module == Module::Dashboard {
                    ui.add_space(8.0);
                }
            }
        });
}
