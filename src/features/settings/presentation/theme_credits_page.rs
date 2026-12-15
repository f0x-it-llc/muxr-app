//! The `/settings/app/theme-credits` route: each community family with its licence and source
//! host, then the bundled `NOTICE.md`. A `#` line is a title; the lines between are one
//! selectable monospace block each, not one widget per line.
use frust::{
    Axis, ButtonStyle, Component, CrossAxisAlignment, EdgeInsets, Either, FlexView, Padding, View,
    WindowMetrics, any, button, column, component, flexible, inflexible, semantics, text,
    use_context,
};
use frust::{rich_text, span};

use crate::AppState;
use crate::responsive::{OnWorkbenchStage, Responsive};
use crate::routes::{Nav, app_nav};
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::themes::{self, ThemeInfo};

use super::widgets::{self, ROW_PAD_X};
use super::workbench_prefs::workbench_prefs;

const BACK_LABEL: &str = "\u{2039} Back";

/// One family of the community themes, as the list at the top of the page shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreditFamily {
    pub name: &'static str,
    /// Distinct licence ids of the family's themes, joined with `/`.
    pub licence: String,
    /// Distinct source hosts of the family's themes, joined with `, `.
    pub hosts: String,
}

/// A piece of the notice: a heading with its `#` count, or a run of body lines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoticeBlock {
    Heading { level: usize, title: String },
    Body(String),
}

/// The community themes: every theme that is not one of Muxr's own.
pub fn community_themes() -> Vec<ThemeInfo> {
    themes::all()
        .into_iter()
        .filter(|info| info.id != themes::MUXR_DARK_ID && info.id != themes::MUXR_LIGHT_ID)
        .collect()
}

/// Families in catalogue order, one entry each.
pub fn credit_families() -> Vec<CreditFamily> {
    let mut families: Vec<CreditFamily> = Vec::new();
    for info in community_themes() {
        let host = source_host(info.source);
        match families
            .iter_mut()
            .find(|family| family.name == info.family)
        {
            Some(family) => {
                push_distinct(&mut family.licence, info.license, "/");
                push_distinct(&mut family.hosts, host, ", ");
            }
            None => families.push(CreditFamily {
                name: info.family,
                licence: info.license.to_string(),
                hosts: host.to_string(),
            }),
        }
    }
    families
}

fn push_distinct(into: &mut String, value: &str, separator: &str) {
    if !into.split(separator).any(|have| have == value) {
        into.push_str(separator);
        into.push_str(value);
    }
}

/// `https://github.com/org/repo` is `github.com`.
fn source_host(source: &str) -> &str {
    let rest = source.split_once("://").map_or(source, |(_, rest)| rest);
    rest.split('/').next().unwrap_or(rest)
}

/// Splits Markdown-ish notice text. A line of three backticks is a fence marker and is dropped;
/// inside a fence a `#` line is body. Blank lines separate paragraphs inside a body block, and
/// a block never starts or ends with one.
pub fn notice_blocks(notice: &str) -> Vec<NoticeBlock> {
    let mut blocks = Vec::new();
    let mut body: Vec<&str> = Vec::new();
    let mut fenced = false;
    let flush = |body: &mut Vec<&str>, blocks: &mut Vec<NoticeBlock>| {
        let joined = body.join("\n");
        let trimmed = joined.trim_matches('\n');
        if !trimmed.trim().is_empty() {
            blocks.push(NoticeBlock::Body(trimmed.to_string()));
        }
        body.clear();
    };
    for line in notice.lines() {
        if line.trim_end() == "```" {
            fenced = !fenced;
            continue;
        }
        let level = line.chars().take_while(|c| *c == '#').count();
        if !fenced && level > 0 && line[level..].starts_with(' ') {
            flush(&mut body, &mut blocks);
            blocks.push(NoticeBlock::Heading {
                level,
                title: line[level..].trim().to_string(),
            });
        } else {
            body.push(line);
        }
    }
    flush(&mut body, &mut blocks);
    blocks
}

pub fn theme_credits_page() -> impl View<AppState> {
    component(ThemeCreditsScreen)
}

pub struct ThemeCreditsScreen;

impl Component for ThemeCreditsScreen {
    type State = ();

    fn init(&self) {}

    fn build(&self, _state: &mut ()) -> impl View<()> {
        let responsive = Responsive::of(use_context::<WindowMetrics>());
        let colors = Palette::from_theme(&active_theme());

        let mut body = Vec::new(); // erasure: keep accumulator into Vec<AnyView>
        body.push(any(widgets::family_header("families", &colors)));
        for family in credit_families() {
            body.push(any(family_line(&family, &colors)));
        }
        for block in notice_blocks(themes::notice()) {
            body.push(match block {
                NoticeBlock::Heading { level, title } => any(heading(level, &title, &colors)),
                NoticeBlock::Body(lines) => any(body_block(&lines, &colors)),
            });
        }
        let page = widgets::page_tone(
            widgets::phone_scroller(body, responsive.wide_clamp),
            &colors,
        );
        if OnWorkbenchStage::of(use_context())
            || (responsive.is_tablet() && workbench_prefs().enabled)
        {
            Either::Left(
                column::<()>()
                    .cross_axis(CrossAxisAlignment::Stretch)
                    .child(component(CreditsBack))
                    .flex(1, page),
            )
        } else {
            Either::Right(page)
        }
    }
}

/// The workbench stage's pushed detail has no bar, so the page carries its own way back.
struct CreditsBack;

impl Component for CreditsBack {
    type State = Nav;

    fn init(&self) -> Nav {
        app_nav()
    }

    fn build(&self, _state: &mut Nav) -> impl View<Nav> {
        let colors = Palette::from_theme(&active_theme());
        widgets::page_tone(
            Padding(
                EdgeInsets::symmetric(ROW_PAD_X, 0.0),
                button(BACK_LABEL, |nav: &mut Nav| nav.pop())
                    .style(ButtonStyle::Ghost)
                    .small(),
            ),
            &colors,
        )
    }
}

fn family_line(family: &CreditFamily, colors: &Palette) -> impl View<()> {
    let theme = active_theme();
    Padding(
        EdgeInsets::symmetric(ROW_PAD_X, 5.0),
        FlexView::new(
            Axis::Horizontal,
            vec![
                flexible(
                    1,
                    text(family.name).style(inked(&theme.type_scale.label_large, colors.fg)),
                ),
                inflexible(
                    text(format!("{} \u{b7} {}", family.licence, family.hosts))
                        .style(inked(&theme.type_scale.label_small, colors.fg_dim)),
                ),
            ],
        )
        .gap(ROW_PAD_X)
        .cross_axis(CrossAxisAlignment::Center),
    )
}

fn heading(level: usize, title: &str, colors: &Palette) -> impl View<()> {
    let theme = active_theme();
    let scale = &theme.type_scale;
    let style = if level <= 1 {
        &scale.title_large
    } else {
        &scale.title_medium
    };
    semantics(Padding(
        EdgeInsets {
            left: ROW_PAD_X,
            top: 18.0,
            right: ROW_PAD_X,
            bottom: 6.0,
        },
        text(title).style(inked(style, colors.fg)),
    ))
    .heading(level.min(6))
    .label(title)
}

/// Selectable where the framework's rich text allows it, which it does without extra work.
fn body_block(lines: &str, colors: &Palette) -> impl View<()> {
    let size = active_theme().type_scale.body_small.size;
    Padding(
        EdgeInsets::symmetric(ROW_PAD_X, 2.0),
        rich_text([span(lines)
            .themed_mono_family()
            .size(size)
            .color(colors.fg_muted)])
        .selectable(true),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_source_url_reduces_to_its_host() {
        assert_eq!(source_host("https://github.com/org/repo"), "github.com");
        assert_eq!(source_host("example.org"), "example.org");
    }

    #[test]
    fn fence_markers_are_dropped_and_hashes_inside_a_fence_stay_body() {
        let blocks =
            notice_blocks("# Title\n\ntext\n\n```\n# not a heading\ncode\n```\n\n## Next\n");
        assert_eq!(
            blocks,
            vec![
                NoticeBlock::Heading {
                    level: 1,
                    title: "Title".into()
                },
                NoticeBlock::Body("text\n\n# not a heading\ncode".into()),
                NoticeBlock::Heading {
                    level: 2,
                    title: "Next".into()
                },
            ]
        );
    }

    #[test]
    fn the_bundled_notice_shows_no_fence_marker_and_every_family_has_a_heading() {
        let blocks = notice_blocks(themes::notice());
        for block in &blocks {
            if let NoticeBlock::Body(lines) = block {
                assert!(!lines.lines().any(|line| line.trim_end() == "```"));
            }
        }
        let headings: Vec<&str> = blocks
            .iter()
            .filter_map(|block| match block {
                NoticeBlock::Heading { title, .. } => Some(title.as_str()),
                NoticeBlock::Body(_) => None,
            })
            .collect();
        for family in credit_families() {
            assert!(headings.contains(&family.name), "{}", family.name);
        }
    }

    #[test]
    fn the_credit_list_leaves_out_the_muxr_family() {
        assert!(credit_families().iter().all(|family| family.name != "Muxr"));
    }
}
