//! Chart Data uses the real grid editor and the hosted dialog footer.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use deckcraft_engine::Session;
use deckcraft_engine::cmd::file::{loaded_file, save_bytes};
use deckcraft_model::{Presentation, ShapeKind};
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;

use crate::{Services, SlideApp};

const ORIGINAL: [Option<f64>; 3] = [Some(50.5), Some(30.2), Some(19.3)];

fn harness() -> Harness<'static, SlideApp> {
    let mut session = Session::with_new();
    session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    session.execute("insert.chart", &json!({})).unwrap();
    let id = session.active().unwrap().current_slide().unwrap().shapes[0].id;
    session.execute("selection.select", &json!({"ids": [id.0]})).unwrap();
    session
        .execute(
            "chart.data",
            &json!({
                "id": id.0,
                "categories": ["Juniper", "Alder", "Cypress"],
                "series": [{"name": "Q1", "values": ORIGINAL}],
            }),
        )
        .unwrap();

    let builder = Harness::builder().with_size(egui::vec2(1440.0, 900.0)).with_step_dt(1.0 / 60.0);
    let mut h = crate::test_harness::harness_with(session, Services::default(), builder, |_| {});
    h.run_steps(3);
    h
}

fn values(presentation: &Presentation) -> &[Option<f64>] {
    presentation
        .slides
        .iter()
        .flat_map(|slide| &slide.shapes)
        .find_map(|shape| match &shape.kind {
            ShapeKind::Chart(chart) => Some(chart.series[0].values.as_slice()),
            _ => None,
        })
        .expect("chart data")
}

fn active_values<'a>(h: &'a Harness<'_, SlideApp>) -> &'a [Option<f64>] {
    values(&h.state().session.active().unwrap().doc)
}

fn open(h: &mut Harness<'_, SlideApp>) {
    h.state_mut().run("app.dialog", json!({"id": "chartData"})).unwrap();
    h.run_steps(3);
    assert!(crate::dialogs::open_keys(&h.ctx).iter().any(|key| key == "chartData"));
}

fn draft(h: &mut Harness<'_, SlideApp>, old: &str, text: &str) {
    h.get_by_role_and_label(Role::Dialog, "Chart Data").get_by_label(old).click();
    h.run_steps(2);
    h.input_mut().events.push(egui::Event::Text(text.into()));
    h.run_steps(2);
}

fn press(h: &mut Harness<'_, SlideApp>, button: &str) {
    h.get_by_role_and_label(Role::Dialog, "Chart Data").get_by_role_and_label(Role::Button, button).click();
    h.run_steps(3);
    assert!(!crate::dialogs::open_keys(&h.ctx).iter().any(|key| key == "chartData"));
}

#[test]
fn chart_data_ok_applies_the_active_edit_with_one_undo_and_a_pptx_round_trip() {
    let mut h = harness();
    let opening_undo = h.state().session.active().unwrap().history.undo.len();
    open(&mut h);
    draft(&mut h, "50.5", "50.57");
    assert_eq!(active_values(&h), ORIGINAL);
    press(&mut h, "OK");

    let expected = [Some(50.57), ORIGINAL[1], ORIGINAL[2]];
    assert_eq!(active_values(&h), expected);
    let active = h.state().session.active().unwrap();
    assert_eq!(active.history.undo.len(), opening_undo + 1);
    let bytes = save_bytes(&active.doc, "pptx").unwrap();
    let reopened = loaded_file("Chart.pptx", &bytes).unwrap();
    assert_eq!(values(&reopened.doc), expected);

    h.state_mut().session.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(active_values(&h), ORIGINAL);
}

#[test]
fn chart_data_ok_matches_enter_for_valid_and_invalid_drafts() {
    for (text, expected) in [("50.57", Some(50.57)), ("invalid", None)] {
        for enter_first in [false, true] {
            let mut h = harness();
            open(&mut h);
            draft(&mut h, "50.5", text);
            if enter_first {
                h.key_press(egui::Key::Enter);
                h.run_steps(2);
            }
            press(&mut h, "OK");
            assert_eq!(active_values(&h), [expected, ORIGINAL[1], ORIGINAL[2]]);
        }
    }
}

#[test]
fn chart_data_cancel_escape_and_untouched_ok_keep_the_original_values() {
    let mut h = harness();
    open(&mut h);
    draft(&mut h, "50.5", "50.57");
    press(&mut h, "Cancel");
    assert_eq!(active_values(&h), ORIGINAL);

    open(&mut h);
    draft(&mut h, "50.5", "70");
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    press(&mut h, "OK");
    assert_eq!(active_values(&h), ORIGINAL);

    open(&mut h);
    press(&mut h, "OK");
    assert_eq!(active_values(&h), ORIGINAL);
}

#[test]
fn chart_data_selection_change_keeps_each_edit_with_its_cell() {
    let mut h = harness();
    open(&mut h);
    draft(&mut h, "50.5", "50.57");
    draft(&mut h, "30.2", "30.27");
    press(&mut h, "OK");
    assert_eq!(active_values(&h), [Some(50.57), Some(30.27), ORIGINAL[2]]);
}
