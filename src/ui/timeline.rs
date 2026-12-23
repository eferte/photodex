//! Frise chronologique à droite de la grille, et liste des événements à gauche.

use super::palette::{ACTIVE, HOVER, MUTED, SOFT, VEIL};
use super::Gallery;
use super::icons::reachable;
use super::scope::Scope;
use super::text_input::{KeyOutcome, typing};
use crate::domain::timeline::{self, Event};
use gpui::{Context, KeyDownEvent, ScrollStrategy, Window, div, prelude::*, px, rgb, rgba};

/// Largeur de la frise et de la liste des événements.
pub(super) const TIMELINE_WIDTH: f32 = 56.0;
pub(super) const EVENTS_WIDTH: f32 = 250.0;

/// Réglage qui garde le nom donné à un événement.
fn name_setting(key: i64) -> String {
    format!("evenement.{key}")
}

impl Gallery {
    /// Vrai quand la grille est classée par date : la frise a alors un sens.
    fn chronological(&self) -> bool {
        match self.scope {
            Scope::Bursts | Scope::Copies | Scope::Failed | Scope::Similar(_) | Scope::BestOf(..) => false,
            Scope::All => self.search.results.is_none(),
            _ => true,
        }
    }

    /// Relit les dates et les événements ; à appeler avant de lister les photos.
    pub(super) fn reload_events(&mut self) {
        let shots = self.catalog.shots().unwrap_or_default();
        self.timeline.events = timeline::events(&shots);
        self.timeline.event_names = self
            .timeline
            .events
            .iter()
            .filter_map(|event| Some((event.key(), self.catalog.setting(&name_setting(event.key())).ok()??)))
            .collect();
        self.timeline.dates = shots.into_iter().map(|shot| (shot.id, shot.taken_at)).collect();
    }

    /// Recalcule les mois de la frise ; à appeler une fois les photos listées.
    pub(super) fn reload_months(&mut self) {
        self.timeline.months = match self.chronological() {
            true => timeline::months(self.ids.iter().map(|id| self.timeline.dates.get(id).map(String::as_str))),
            false => Vec::new(),
        };
        let several_years = self.timeline.months.first().map(|month| month.year) != self.timeline.months.last().map(|month| month.year);
        // Naissance connue : chaque mois dit aussi l'âge de la personne choisie.
        let aged = |first: usize| {
            let taken_at = self.timeline.dates.get(self.ids.get(first)?)?;
            Some(crate::domain::age::label(crate::domain::age::months_old(self.keepsakes.born.as_deref()?, taken_at)?))
        };
        let label = |month: &timeline::Month| match aged(month.first) {
            Some(age) => format!("{} · {age}", month.label(several_years)),
            None => month.label(several_years),
        };
        self.timeline.month_starts = self.timeline.months.iter().map(|month| (month.first, label(month))).collect();
    }

    /// Largeur prise par la frise et la liste des événements.
    pub(super) fn side_width(&self) -> f32 {
        let timeline = if self.timeline.months.len() > 1 { TIMELINE_WIDTH } else { 0.0 };
        timeline + if self.timeline.open { EVENTS_WIDTH } else { 0.0 }
    }

    pub(super) fn event(&self, key: i64) -> Option<&Event> {
        self.timeline.events.iter().find(|event| event.key() == key)
    }

    fn event_title(&self, event: &Event) -> String {
        self.timeline.event_names.get(&event.key()).cloned().unwrap_or_else(|| event.title())
    }

    /// Étiquette du mois, sur la première photo de chaque mois.
    pub(super) fn month_badge(label: String) -> impl IntoElement {
        div()
            .absolute()
            .top(px(8.0))
            .left(px(40.0))
            .px_2()
            .rounded_md()
            .bg(rgba(VEIL))
            .text_xs()
            .child(label)
    }

    /// La frise : un bouton par mois, l'année en tête de chaque série.
    pub(super) fn render_timeline(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        if self.timeline.months.len() < 2 {
            return None;
        }
        let columns = self.grid.layout.0.max(1);
        let current = self.timeline.months.iter().rposition(|month| month.first <= self.grid.cursor);
        let mut year = None;
        let mut entries = Vec::new();
        for (i, month) in self.timeline.months.iter().enumerate() {
            // Le mois en cours change (clavier, clic) : la frise défile pour le montrer.
            if current == Some(i) && self.timeline.followed.replace(current) != current {
                self.timeline.months_scroll.scroll_to_item(entries.len());
            }
            if year != Some(month.year) {
                year = Some(month.year);
                entries.push(div().pt_2().font_weight(gpui::FontWeight::BOLD).child(month.year.to_string()).into_any_element());
            }
            let first = month.first;
            let button = div()
                .id(("month", i))
                .px_1()
                .rounded_md()
                .cursor_pointer()
                .text_color(rgb(SOFT))
                .when(current == Some(i), |button| button.bg(rgb(ACTIVE)).text_color(rgb(0xffffff)))
                .hover(|style| style.bg(rgb(HOVER)))
                .child(month.label(false))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.grid.cursor = first;
                    this.grid.scroll.scroll_to_item(first / columns, ScrollStrategy::Top);
                    this.grid.focus.focus(window, cx);
                    cx.notify();
                }));
            entries.push(reachable(button, format!("Aller à {}", month.label(true))).into_any_element());
        }
        Some(
            div()
                .id("timeline")
                .w(px(TIMELINE_WIDTH))
                .flex_none()
                .h_full()
                .overflow_y_scroll()
                .track_scroll(&self.timeline.months_scroll)
                .pl_1()
                .pr(px(10.0))
                .flex()
                .flex_col()
                .text_xs()
                .children(entries),
        )
    }

    pub(super) fn toggle_events(&mut self, cx: &mut Context<Self>) {
        self.timeline.open = !self.timeline.open;
        cx.notify();
    }

    fn on_event_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Scope::Event(key) = self.scope else { return };
        match self.timeline.name.on_key(event, cx) {
            KeyOutcome::Submitted => {
                if let Err(err) = self.catalog.set_setting(&name_setting(key), self.timeline.name.text.trim()) {
                    self.tell(super::words::said(&err));
                }
                self.reload(cx);
                self.grid.focus.focus(window, cx);
            }
            KeyOutcome::Cancelled => self.grid.focus.focus(window, cx),
            KeyOutcome::Edited => {}
            KeyOutcome::Ignored => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Liste des événements, du plus récent au plus ancien ; celui qu'on
    /// regarde peut être renommé.
    pub(super) fn render_events(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        if !self.timeline.open {
            return None;
        }
        let shown = match self.scope {
            Scope::Event(key) => Some(key),
            _ => None,
        };
        let rows: Vec<_> = self
            .timeline
            .events
            .iter()
            .enumerate()
            .map(|(i, event)| {
                let (key, title) = (event.key(), self.event_title(event));
                let row = div()
                    .id(("event", i))
                    .flex()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .when(shown == Some(key), |row| row.bg(rgb(ACTIVE)))
                    .hover(|style| style.bg(rgb(HOVER)))
                    .child(div().flex_1().min_w_0().truncate().child(title.clone()))
                    .child(div().text_color(rgb(SOFT)).child(event.ids.len().to_string()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_scope(Scope::Event(key), cx);
                        let name = this.timeline.event_names.get(&key).cloned().unwrap_or_default();
                        this.timeline.name.text = name;
                    }));
                reachable(row, title)
            })
            .collect();
        let rename = shown.is_some().then(|| {
            self.timeline.name
                .render("event-name", "Nommer cet événement", window, typing(cx, |this| Some(&mut this.timeline.name)))
                .min_w(px(EVENTS_WIDTH - 24.0))
                .on_key_down(cx.listener(Self::on_event_key))
        });
        Some(
            div()
                .id("events")
                .w(px(EVENTS_WIDTH))
                .flex_none()
                .h_full()
                .overflow_y_scroll()
                .track_scroll(&self.timeline.scroll)
                .on_key_down(super::scroll::keys(&self.timeline.scroll))
                .px_2()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().text_xs().text_color(rgb(MUTED)).child(match rows.len() {
                    0 => "Aucun événement : il faut au moins cinq photos prises dans la foulée.".to_string(),
                    n => super::words::count(n, "événement"),
                }))
                .children(rename)
                .children(rows),
        )
    }
}
