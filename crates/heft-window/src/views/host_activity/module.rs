use egui::{Id, Rect, Ui, Vec2};
use heft_ui::{IconKind, PillStyle, Theme, icon_pill_button, tr};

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
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(2.0, 4.0);
        for module in Module::ALL {
            let (id, active) = (key.with(module), module == chosen);
            let (icon, label) = (module.icon(), module.label());
            let style = if active {
                PillStyle::Subtle
            } else {
                PillStyle::Ghost
            };
            if icon_pill_button(ui, id, icon, label, active, style, theme).clicked() {
                chosen = module;
            }
        }
    });
    ui.add_space(8.0);
    ui.data_mut(|data| data.insert_temp(key, chosen));
    (chosen, ui.available_rect_before_wrap())
}
