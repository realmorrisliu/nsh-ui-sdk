#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;

use nsh_ui_behaviors::{
    ListboxConfig, ListboxEngine, ListboxItem, ListboxMove, SpatialCandidate, SpatialDirection,
    SpatialRect, fuzzy_filter, fuzzy_score, nearest_in_direction, spatial_move,
};
use serde_json::Value;

fn load_fixture() -> Value {
    let mut path = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    path.push("../../spec/fixtures/behaviors-core.json");
    let raw = std::fs::read_to_string(&path).expect("read behaviors-core.json");
    serde_json::from_str(&raw).expect("parse behaviors-core.json")
}

fn parse_direction(s: &str) -> SpatialDirection {
    match s {
        "up" => SpatialDirection::Up,
        "down" => SpatialDirection::Down,
        "left" => SpatialDirection::Left,
        "right" => SpatialDirection::Right,
        other => panic!("unknown direction: {other}"),
    }
}

fn parse_rect(v: &Value) -> SpatialRect {
    SpatialRect::new(
        v["x"].as_f64().unwrap(),
        v["y"].as_f64().unwrap(),
        v["width"].as_f64().unwrap(),
        v["height"].as_f64().unwrap(),
    )
}

#[test]
fn golden_behaviors_core_fuzzy_parity() {
    let fixture = load_fixture();
    for case in fixture["fuzzyScoreCases"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        let text = case["text"].as_str().unwrap();
        let query = case["query"].as_str().unwrap();
        let expected = case["expected"].as_f64().unwrap();
        let actual = fuzzy_score(text, query);
        assert!(
            (actual - expected).abs() <= 1e-9,
            "fuzzyScore case `{id}` mismatch: actual={actual} expected={expected}"
        );
    }

    for case in fixture["fuzzyFilterCases"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        let items: Vec<String> = case["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect();
        let query = case["query"].as_str().unwrap();
        let expected: Vec<&str> = case["expectedOrder"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        let actual: Vec<&str> = fuzzy_filter(&items, query, |s| s.as_str())
            .into_iter()
            .map(|m| m.item.as_str())
            .collect();
        assert_eq!(actual, expected, "fuzzyFilter case `{id}` mismatch");
    }
}

#[test]
fn golden_behaviors_core_spatial_parity() {
    let fixture = load_fixture();
    for case in fixture["spatialCases"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        let dir = parse_direction(case["direction"].as_str().unwrap());
        let candidates: Vec<SpatialCandidate<String>> = case["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| {
                SpatialCandidate::new(
                    c["key"].as_str().unwrap().to_string(),
                    parse_rect(&c["rect"]),
                )
                .disabled(c["disabled"].as_bool().unwrap_or(false))
            })
            .collect();
        let expected = case["expected"].as_str();
        let actual = if let Some(origin) = case.get("origin").filter(|v| !v.is_null()) {
            nearest_in_direction(parse_rect(origin), &candidates, dir, None).map(String::as_str)
        } else {
            let cur = case["currentKey"].as_str().map(str::to_string);
            spatial_move(&candidates, cur.as_ref(), dir).map(String::as_str)
        };
        assert_eq!(actual, expected, "spatial case `{id}` mismatch");
    }
}

#[test]
fn golden_behaviors_core_listbox_parity() {
    let fixture = load_fixture();
    for case in fixture["listboxCases"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        let loop_nav = case["loop"].as_bool().unwrap();
        let page_size = case["pageSize"].as_u64().unwrap() as usize;
        let items: Vec<ListboxItem<String>> = case["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|it| {
                let mut item = ListboxItem::new(
                    it["key"].as_str().unwrap().to_string(),
                    it["label"].as_str().unwrap().to_string(),
                )
                .disabled(it["disabled"].as_bool().unwrap_or(false));
                if let Some(kws) = it.get("keywords").and_then(|v| v.as_array()) {
                    item = item.keywords(kws.iter().map(|k| k.as_str().unwrap().to_string()));
                }
                item
            })
            .collect();

        let mut engine = ListboxEngine::new(
            items,
            ListboxConfig {
                loop_nav,
                default_page_size: page_size,
                ..Default::default()
            },
        );

        for (step_idx, step) in case["steps"].as_array().unwrap().iter().enumerate() {
            match step["op"].as_str().unwrap() {
                "query" => {
                    engine.set_query(step["value"].as_str().unwrap());
                }
                "move" => {
                    let cmd = match step["cmd"].as_str().unwrap() {
                        "next" => ListboxMove::Next,
                        "prev" => ListboxMove::Prev,
                        "first" => ListboxMove::First,
                        "last" => ListboxMove::Last,
                        "pageUp" => ListboxMove::PageUp(page_size),
                        "pageDown" => ListboxMove::PageDown(page_size),
                        other => panic!("unknown listbox move: {other}"),
                    };
                    engine.navigate(cmd);
                }
                other => panic!("unknown listbox op: {other}"),
            }
            if let Some(exp_filtered) = step.get("expectFiltered").and_then(|v| v.as_array()) {
                let actual_filtered: Vec<&str> = engine
                    .filtered_items()
                    .into_iter()
                    .map(|i| i.key.as_str())
                    .collect();
                let exp: Vec<&str> = exp_filtered.iter().map(|v| v.as_str().unwrap()).collect();
                assert_eq!(
                    actual_filtered, exp,
                    "listbox `{id}` step {step_idx} filtered mismatch"
                );
            }
            assert_eq!(
                engine.highlighted().map(String::as_str),
                step["expectHighlighted"].as_str(),
                "listbox `{id}` step {step_idx} highlight mismatch"
            );
        }
    }
}
