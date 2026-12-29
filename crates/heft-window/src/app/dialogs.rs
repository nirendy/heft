use super::HeftApp;
use crate::state::{AddSshModal, HostRuntimeState, RulesRemoval};
use egui::RichText;
use heft_application::WorkerCommand;
use heft_core::{HostId, Resource};
use heft_lenses::{DimensionDef, DimensionPolicy, LensConfig, LensViewDef};
use heft_remote::{HostKind, HostProfile, save_custom_hosts};
use heft_ui::{
    Dialog, DialogAnswer, DialogBody, PillStyle, Theme, dialog_field, dialog_fields, tr,
};
use std::num::NonZeroU16;

fn is_blank(text: &str) -> bool {
    text.trim().is_empty()
}

fn text_or(text: &str, fallback: &str) -> String {
    if is_blank(text) {
        fallback
    } else {
        text.trim()
    }
    .to_owned()
}

fn parse_port(text: &str) -> Result<Option<u16>, &'static str> {
    if is_blank(text) {
        return Ok(None);
    }
    let port = text.trim().parse::<NonZeroU16>();
    port.map(|port| Some(port.get()))
        .map_err(|_| tr!(port_out_of_range))
}

fn followers<'a>(lenses: &'a LensConfig, lens: &'a str) -> Vec<&'a str> {
    let mut found = vec![lens];
    let mut next = 0;
    while let Some(&from) = found.get(next) {
        for known in &lenses.dimensions {
            let follows = known.derive.as_ref().is_some_and(|rule| rule.from == from);
            if follows && !found.contains(&known.dimension.as_str()) {
                found.push(&known.dimension);
            }
        }
        next += 1;
    }
    found.split_off(1)
}

fn lens_losses(lenses: &LensConfig, lens: &str) -> Vec<String> {
    let known = lenses.dimension(lens);
    let rules = known.map_or(0, |known| {
        let derived = known.derive.as_ref().map_or(0, |rule| rule.map.len());
        let marked: usize = known.marks.values().map(Vec::len).sum();
        known.each.len() + derived + marked
    });
    let followers = followers(lenses, lens);
    let lost = |name: &String| name == lens || followers.contains(&name.as_str());
    let views = lenses
        .views
        .iter()
        .filter(|view| view.route.arrange.iter().any(lost) || view.route.filters.keys().any(lost));
    losses(rules, tr!(delete_stops_lenses), &followers, views)
}

fn mark_losses(lenses: &LensConfig, lens: &str, mark: &str) -> Vec<String> {
    let known = lenses.dimension(lens);
    let rules = known.and_then(|known| known.marks.get(mark));
    let follows = |known: &&DimensionDef| {
        let rule = known.derive.as_ref();
        rule.is_some_and(|rule| rule.from == lens && rule.map.contains_key(mark))
    };
    let followers = lenses.dimensions.iter().filter(follows);
    let followers: Vec<&str> = followers.map(|known| known.dimension.as_str()).collect();
    let shows = |view: &&LensViewDef| {
        let shown = view.route.filters.get(lens);
        shown.is_some_and(|shown| shown.as_deref() == Some(mark))
    };
    let views = lenses.views.iter().filter(shows);
    let rules = rules.map_or(0, Vec::len);
    losses(rules, tr!(delete_changes_lenses), &followers, views)
}

fn losses<'a>(
    rules: usize,
    lenses_text: &str,
    followers: &[&str],
    views: impl Iterator<Item = &'a LensViewDef>,
) -> Vec<String> {
    let mut losses = vec![format!(tr!(delete_loses_rules_fmt), count = rules)];
    if !followers.is_empty() {
        losses.push(format!("{lenses_text} {}", followers.join(", ")));
    }
    let views: Vec<&str> = views.map(|view| view.name.as_str()).collect();
    if !views.is_empty() {
        losses.push(format!(
            tr!(delete_changes_views_fmt),
            names = views.join(", ")
        ));
    }
    losses
}

impl HeftApp {
    pub(super) fn render_add_host_dialog(&mut self, ctx: &egui::Context, theme: &Theme) {
        if !self.add_ssh.open {
            return;
        }
        let form = &mut self.add_ssh;
        let answer = Dialog {
            title: tr!(add_ssh_host),
            confirm: tr!(add_host),
            style: PillStyle::Primary,
        }
        .show(ctx, theme, |ui| {
            let intro = tr!(connect_any_reachable_ssh_machine_with_optional_heft);
            ui.label(RichText::new(intro).color(theme.text_dim));
            ui.add_space(4.0);
            let target = dialog_fields(ui, |ui| {
                let target = dialog_field(ui, tr!(ssh_target_host), &mut form.target, "");
                dialog_field(ui, tr!(label), &mut form.label, form.target.trim());
                dialog_field(ui, tr!(user_optional), &mut form.user, "");
                dialog_field(ui, tr!(port_optional), &mut form.port, "22");
                dialog_field(ui, tr!(default_path), &mut form.default_path, "~");
                target
            });
            let blocked = if is_blank(&form.target) {
                Some(tr!(enter_ssh_target))
            } else {
                parse_port(&form.port).err()
            };
            DialogBody {
                first_field: Some(target),
                blocked,
            }
        });
        match answer {
            DialogAnswer::Pending => {}
            DialogAnswer::Cancelled => form.open = false,
            DialogAnswer::Confirmed => {
                let target = form.target.trim().to_owned();
                let profile = HostProfile {
                    id: HostId::ssh(&target),
                    label: text_or(&form.label, &target),
                    kind: HostKind::Ssh {
                        target,
                        user: (!is_blank(&form.user)).then(|| form.user.trim().to_owned()),
                        port: parse_port(&form.port).ok().flatten(),
                        identity_file: None,
                        default_path: text_or(&form.default_path, "~"),
                    },
                    from_ssh_config: false,
                };
                self.add_host(profile);
            }
        }
    }

    fn add_host(&mut self, profile: HostProfile) {
        let id = profile.id.clone();
        let _ = self
            .worker
            .tx
            .send(WorkerCommand::RegisterHost(profile.clone()));
        if !self.settings.host_visible(&id) {
            self.settings.set_host_visible(&id, true);
            self.persist_settings();
        }
        if !self.hosts_order.contains(&id) {
            self.hosts_order.push(id.clone());
        }
        self.hosts.insert(id, HostRuntimeState::new(profile));
        let profiles: Vec<HostProfile> = self
            .hosts
            .values()
            .map(|host| host.profile.clone())
            .collect();
        match save_custom_hosts(&self.settings.resolved_hosts_path(), &profiles) {
            Ok(()) => {
                self.add_ssh = AddSshModal {
                    default_path: "~".into(),
                    ..Default::default()
                }
            }
            Err(error) => self.push_toast(error.to_string(), true),
        }
    }

    pub(super) fn render_save_snapshot_dialog(&mut self, ctx: &egui::Context, theme: &Theme) {
        if !self.save_snap_modal.open {
            return;
        }
        let host_id = self.pane.host_id.clone();
        let has_scan = self
            .hosts
            .get(&host_id)
            .is_some_and(|host| host.scan.live_disk().is_some());
        let host_name = self.host_name(&host_id);
        let form = &mut self.save_snap_modal;
        let answer = Dialog {
            title: tr!(save_snapshot),
            confirm: tr!(save_snapshot),
            style: PillStyle::Primary,
        }
        .show(ctx, theme, |ui| {
            let intro = format!(tr!(save_last_scan_of_host_fmt), host = host_name);
            ui.label(RichText::new(intro).color(theme.text_dim));
            ui.add_space(4.0);
            let label = egui::TextEdit::singleline(&mut form.label)
                .hint_text(tr!(label_optional_e_g_before_cargo_clean))
                .desired_width(f32::INFINITY);
            DialogBody {
                first_field: Some(ui.add(label)),
                blocked: (!has_scan).then_some(tr!(scan_before_saving)),
            }
        });
        if answer == DialogAnswer::Pending {
            return;
        }
        form.open = false;
        if answer == DialogAnswer::Confirmed {
            let label = form.label.trim().to_owned();
            self.save_scan(&host_id, label);
        }
    }

    pub(super) fn render_new_dimension_dialog(&mut self, ctx: &egui::Context, theme: &Theme) {
        if !self.new_dim_modal.open {
            return;
        }
        let form = &mut self.new_dim_modal;
        let dimensions = &mut self.lens_cfg.dimensions;
        let answer = Dialog {
            title: tr!(new_dimension),
            confirm: tr!(create_dimension),
            style: PillStyle::Primary,
        }
        .show(ctx, theme, |ui| {
            let name = dialog_fields(ui, |ui| {
                let hint = tr!(e_g_owner_retention);
                let name = dialog_field(ui, tr!(dimension_name), &mut form.name, hint);
                let hint = tr!(what_question_does_it_answer);
                dialog_field(ui, tr!(question), &mut form.question, hint);
                name
            });
            let typed = form.name.trim();
            let is_taken = dimensions.iter().any(|known| known.dimension == typed);
            let blocked = if typed.is_empty() {
                Some(tr!(enter_name))
            } else {
                is_taken.then_some(tr!(name_is_taken))
            };
            DialogBody {
                first_field: Some(name),
                blocked,
            }
        });
        if answer == DialogAnswer::Pending {
            return;
        }
        form.open = false;
        if answer == DialogAnswer::Confirmed {
            dimensions.push(DimensionDef {
                dimension: form.name.trim().to_owned(),
                policy: DimensionPolicy {
                    question: form.question.trim().to_owned(),
                    resources: Resource::ALL.to_vec(),
                    manual: false,
                    highlight_mark: None,
                },
                marks: std::collections::BTreeMap::new(),
                each: Vec::new(),
                derive: None,
            });
            self.studio.selected_dim_idx = dimensions.len() - 1;
            self.edit_rules();
        }
    }

    pub(super) fn render_add_rule_dialog(&mut self, ctx: &egui::Context, theme: &Theme) {
        if !self.add_rule_modal.open {
            return;
        }
        let form = &mut self.add_rule_modal;
        let Some(dimension) = self.lens_cfg.dimensions.get_mut(form.dimension_idx) else {
            form.open = false;
            return;
        };
        let answer = Dialog {
            title: &format!(tr!(add_rule_fmt), dim_label = dimension.dimension),
            confirm: tr!(add_rule),
            style: PillStyle::Primary,
        }
        .show(ctx, theme, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut form.is_each, false, tr!(mark_pattern));
                ui.selectable_value(&mut form.is_each, true, tr!(dynamic_child_each));
            });
            ui.add_space(4.0);
            let first = dialog_fields(ui, |ui| {
                if form.is_each {
                    return dialog_field(ui, tr!(pattern), &mut form.pattern, tr!(e_g_repos));
                }
                let hint = tr!(e_g_regenerable_work);
                let mark = dialog_field(ui, tr!(category_mark), &mut form.mark, hint);
                let hint = tr!(e_g_path_or_target);
                dialog_field(ui, tr!(pattern), &mut form.pattern, hint);
                mark
            });
            let blocked = if !form.is_each && is_blank(&form.mark) {
                Some(tr!(enter_mark))
            } else {
                is_blank(&form.pattern).then_some(tr!(enter_pattern))
            };
            DialogBody {
                first_field: Some(first),
                blocked,
            }
        });
        if answer == DialogAnswer::Pending {
            return;
        }
        form.open = false;
        if answer == DialogAnswer::Confirmed {
            let pattern = form.pattern.trim().to_owned();
            if form.is_each {
                dimension.each.push(pattern);
                self.edit_rules();
            } else {
                let mark = form.mark.trim().to_owned();
                let name = dimension.dimension.clone();
                self.assign_path_to_mark(name, mark, pattern);
            }
        }
    }

    pub(super) fn render_rules_removal_dialog(&mut self, ctx: &egui::Context, theme: &Theme) {
        let Some(removal) = self.studio.removal.clone() else {
            return;
        };
        let (title, losses) = match &removal {
            RulesRemoval::Lens(lens) => (
                format!(tr!(delete_lens_title_fmt), lens = lens),
                lens_losses(&self.lens_cfg, lens),
            ),
            RulesRemoval::Mark { lens, mark } => (
                format!(tr!(delete_mark_title_fmt), mark = mark, lens = lens),
                mark_losses(&self.lens_cfg, lens, mark),
            ),
        };
        let answer = Dialog {
            title: &title,
            confirm: tr!(delete),
            style: PillStyle::Danger,
        }
        .show(ctx, theme, |ui| {
            for loss in losses {
                ui.label(RichText::new(loss).color(theme.text_dim));
            }
            DialogBody::default()
        });
        if answer == DialogAnswer::Pending {
            return;
        }
        self.studio.removal = None;
        if answer == DialogAnswer::Confirmed {
            self.remove_rules(&removal);
        }
    }

    fn remove_rules(&mut self, removal: &RulesRemoval) {
        let lenses = &mut self.lens_cfg;
        match removal {
            RulesRemoval::Lens(lens) => {
                let mut known = lenses.dimensions.iter();
                let Some(at) = known.position(|known| known.dimension == *lens) else {
                    return;
                };
                lenses.dimensions.remove(at);
                for view in &mut lenses.views {
                    view.route.arrange.retain(|used| used != lens);
                    view.route.filters.remove(lens);
                }
                self.pane.drop_lens(lens);
                let shown = &mut self.studio.selected_dim_idx;
                if *shown > at || *shown == lenses.dimensions.len() {
                    *shown = shown.saturating_sub(1);
                }
            }
            RulesRemoval::Mark { lens, mark } => {
                let mut known = lenses.dimensions.iter_mut();
                if let Some(known) = known.find(|known| known.dimension == *lens) {
                    known.marks.remove(mark);
                }
            }
        }
        self.edit_rules();
    }

    pub(super) fn render_exclusion_dialog(&mut self, ctx: &egui::Context, theme: &Theme) {
        if !self.add_excl_modal.open {
            return;
        }
        let form = &mut self.add_excl_modal;
        let excluded = &mut self.settings.exclude_names;
        let answer = Dialog {
            title: tr!(exclude_folder_or_file_name),
            confirm: tr!(add_exclusion),
            style: PillStyle::Primary,
        }
        .show(ctx, theme, |ui| {
            let field = egui::TextEdit::singleline(&mut form.pattern)
                .hint_text(tr!(e_g_ds_store_node_modules))
                .desired_width(f32::INFINITY);
            let field = ui.add(field);
            let name = form.pattern.trim();
            let is_listed = excluded.iter().any(|listed| listed == name);
            let blocked = if name.is_empty() {
                Some(tr!(enter_name))
            } else {
                is_listed.then_some(tr!(already_excluded))
            };
            DialogBody {
                first_field: Some(field),
                blocked,
            }
        });
        if answer == DialogAnswer::Pending {
            return;
        }
        form.open = false;
        if answer == DialogAnswer::Confirmed {
            excluded.push(form.pattern.trim().to_owned());
            self.persist_settings();
        }
    }
}
