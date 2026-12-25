use super::super::operator::rules;
use anyhow::{Context, Result, bail, ensure};
use clap::Args;
use heft_core::snapshot::ChangeResource;
use heft_lenses::{
    DimensionDef, LensConfig, LensEngine, LensRoute, ResourceKind, default_lens_config_path,
};

#[derive(Args, Debug)]
pub(super) struct RouteArgs {
    #[arg(
        long,
        value_name = "DIM,DIM",
        conflicts_with = "view",
        help = "Group by these lens dimensions, in order, e.g. Care,Material"
    )]
    lens_route: Option<String>,
    #[arg(
        long,
        value_name = "NAME",
        help = "Use a saved view from `heft lenses`, e.g. \"regenerable cleanup\""
    )]
    view: Option<String>,
    #[arg(
        long,
        value_name = "DIM=MARK",
        help = "Keep only this mark; repeatable. DIM= keeps only unmarked items"
    )]
    focus: Vec<String>,
}

pub(super) struct Lens {
    pub engine: LensEngine,
    pub route: LensRoute,
    pub resource: ChangeResource,
}

pub(super) fn kind(resource: ChangeResource) -> ResourceKind {
    match resource {
        ChangeResource::Disk => ResourceKind::Disk,
        ChangeResource::Cpu => ResourceKind::Cpu,
        ChangeResource::Memory => ResourceKind::Memory,
    }
}

fn dimension<'a>(
    config: &'a LensConfig,
    name: &str,
    resource: ResourceKind,
) -> Result<&'a DimensionDef> {
    config
        .dimension(name)
        .filter(|d| d.applies_to(resource))
        .with_context(|| {
            let known: Vec<&str> = config
                .dimensions
                .iter()
                .filter(|d| d.applies_to(resource))
                .map(|d| d.dimension.as_str())
                .collect();
            format!(
                "no {} dimension \"{name}\"; choose from {}",
                resource.as_str(),
                known.join(", ")
            )
        })
}

impl RouteArgs {
    pub(super) fn is_empty(&self) -> bool {
        self.lens_route.is_none() && self.view.is_none() && self.focus.is_empty()
    }

    pub(super) fn resolve(
        &self,
        asked: Option<ChangeResource>,
        fallback: ChangeResource,
    ) -> Result<Lens> {
        let engine = rules(&default_lens_config_path())?;
        let config = engine.config();
        let mut resource = asked.unwrap_or(fallback);
        let mut route = LensRoute::default();
        if let Some(name) = &self.view {
            let view = config.view(name).with_context(|| {
                let known: Vec<&str> = config.views.iter().map(|v| v.name.as_str()).collect();
                format!("no saved view \"{name}\"; choose from {}", known.join(", "))
            })?;
            if asked.is_none() {
                resource = match view.resource {
                    ResourceKind::Disk => ChangeResource::Disk,
                    ResourceKind::Cpu => ChangeResource::Cpu,
                    ResourceKind::Memory => ChangeResource::Memory,
                };
            }
            for name in view.route.arrange.iter().chain(view.route.filters.keys()) {
                dimension(config, name, kind(resource))?;
            }
            route = view.route.clone();
        }
        for name in self.lens_route.iter().flat_map(|order| order.split(',')) {
            let name = &dimension(config, name.trim(), kind(resource))?.dimension;
            ensure!(!route.arrange.contains(name), "repeated dimension {name}");
            route.arrange.push(name.clone());
        }
        let mut focused = Vec::new();
        for filter in &self.focus {
            let (name, mark) = filter
                .split_once('=')
                .with_context(|| format!("expected --focus DIM=MARK, got \"{filter}\""))?;
            let dim = dimension(config, name.trim(), kind(resource))?;
            ensure!(
                !focused.contains(&&dim.dimension),
                "repeated focus {}",
                dim.dimension
            );
            focused.push(&dim.dimension);
            let mark = dim
                .known_marks()
                .into_iter()
                .find(|known| known.eq_ignore_ascii_case(mark))
                .unwrap_or(mark);
            route.filters.insert(
                dim.dimension.clone(),
                (!mark.is_empty()).then(|| mark.to_owned()),
            );
        }
        Ok(Lens {
            engine,
            route,
            resource,
        })
    }
}

impl Lens {
    pub(super) fn describe(&self) -> String {
        let mut text = self.route.arrange.join(" > ");
        for (dim, mark) in &self.route.filters {
            if !text.is_empty() {
                text.push_str(" · ");
            }
            text.push_str(&format!("{dim}={}", mark.as_deref().unwrap_or("")));
        }
        text
    }

    pub(super) fn require_match(&self, total: u64) -> Result<()> {
        if total > 0 || self.route.filters.is_empty() {
            return Ok(());
        }
        let known: Vec<String> = self
            .engine
            .config()
            .dimensions
            .iter()
            .filter(|d| self.route.filters.contains_key(&d.dimension))
            .map(|d| {
                let marks: Vec<&str> = d.known_marks().into_iter().collect();
                format!(
                    "{} marks: {}",
                    d.dimension,
                    super::render::shortlist(&marks)
                )
            })
            .collect();
        bail!("nothing matches {}; {}", self.describe(), known.join("; "))
    }
}
