use switchboard::{
    stored::Stored,
    view::{History, Window, envelope_stored},
};

fn history() -> History {
    History {
        version: 1,
        generated_at: 100_000,
        agents: Vec::new(),
        usage: Vec::new(),
        activity: Vec::new(),
        focus: Vec::new(),
    }
}

fn window() -> Window {
    Window {
        day: "test".into(),
        start: 10_000,
        end: 50_000,
    }
}

#[cfg(not(feature = "attention"))]
#[test]
fn should_leave_out_the_operator_key_when_the_attention_feature_is_off() {
    let data = envelope_stored(history(), &window(), &Stored::default());
    assert!(data.get("operator").is_none());
}

#[cfg(feature = "attention")]
mod attention {
    use super::*;
    use serde_json::json;
    use std::path::PathBuf;
    use switchboard::{
        federation::RemoteKey,
        model::{
            agents::AgentKey,
            operator::{Ctx, OperatorRow, Reason, Who},
        },
    };

    fn local() -> Ctx {
        Ctx::Session(Who::Local(AgentKey::from_parts(42, 7, 1)))
    }

    fn stored(rows: Vec<OperatorRow>) -> Stored {
        Stored {
            operator: rows,
            ..Default::default()
        }
    }

    #[test]
    fn should_add_four_empty_lists_when_the_feature_is_on_and_no_rows_exist() {
        let data = envelope_stored(history(), &window(), &Stored::default());
        assert_eq!(
            data["operator"],
            json!({"contexts": [], "switches": [], "recovery": [], "away": [], "since": null})
        );
    }

    #[test]
    fn should_encode_each_row_kind_as_offset_and_length_when_rows_lie_inside_the_window() {
        let rows = vec![
            OperatorRow::Context {
                start: 12_000,
                end: 15_000,
                ctx: local(),
            },
            OperatorRow::Context {
                start: 15_000,
                end: 20_000,
                ctx: Ctx::Project(PathBuf::from("/work/a")),
            },
            OperatorRow::Switch {
                at: 15_000,
                from: local(),
                to: Ctx::Project(PathBuf::from("/work/a")),
                reason: Reason::Project,
            },
            OperatorRow::Recovery {
                start: 15_000,
                end: 18_000,
            },
            OperatorRow::Away {
                start: 30_000,
                end: 40_000,
            },
        ];
        let data = envelope_stored(history(), &window(), &stored(rows));
        assert_eq!(
            data["operator"],
            json!({
                "contexts": [[2_000, 3_000, ["session", "42:7"]], [5_000, 5_000, ["project", "/work/a"]]],
                "switches": [[5_000, ["session", "42:7"], ["project", "/work/a"], "project"]],
                "recovery": [[5_000, 3_000]],
                "away": [[20_000, 10_000]],
                "since": null,
            })
        );
    }

    #[test]
    fn should_name_each_switch_reason_when_switches_are_encoded() {
        let switch = |at, reason| OperatorRow::Switch {
            at,
            from: local(),
            to: Ctx::Elsewhere,
            reason,
        };
        let rows = vec![
            switch(11_000, Reason::Session),
            switch(12_000, Reason::Project),
            switch(13_000, Reason::Resumed),
        ];
        let data = envelope_stored(history(), &window(), &stored(rows));
        let reasons: Vec<_> = data["operator"]["switches"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s[3].clone())
            .collect();
        assert_eq!(
            reasons,
            vec![json!("session"), json!("project"), json!("resumed")]
        );
        assert_eq!(data["operator"]["switches"][0][2], json!(["elsewhere"]));
    }

    #[test]
    fn should_encode_a_remote_session_by_its_selector_when_the_who_is_remote() {
        let key = RemoteKey {
            host: "h1".into(),
            boot: "0123456789abcdef0123456789abcdef".into(),
            pid: 4,
            starttime: 8,
        };
        let rows = vec![OperatorRow::Context {
            start: 11_000,
            end: 12_000,
            ctx: Ctx::Session(Who::Remote(key.clone())),
        }];
        let data = envelope_stored(history(), &window(), &stored(rows));
        assert_eq!(
            data["operator"]["contexts"][0][2],
            json!(["session", key.selector()])
        );
    }

    #[test]
    fn should_clip_spans_to_the_window_when_they_cross_its_edges() {
        let rows = vec![
            OperatorRow::Context {
                start: 5_000,
                end: 12_000,
                ctx: local(),
            },
            OperatorRow::Context {
                start: 48_000,
                end: 90_000,
                ctx: local(),
            },
            OperatorRow::Away {
                start: 0,
                end: 20_000,
            },
        ];
        let data = envelope_stored(history(), &window(), &stored(rows));
        assert_eq!(
            data["operator"]["contexts"][0],
            json!([0, 2_000, ["session", "42:7"]])
        );
        assert_eq!(
            data["operator"]["contexts"][1],
            json!([38_000, 2_000, ["session", "42:7"]])
        );
        assert_eq!(data["operator"]["away"], json!([[0, 10_000]]));
    }

    #[test]
    fn should_drop_rows_outside_the_window_or_with_no_length_when_encoding() {
        let rows = vec![
            OperatorRow::Context {
                start: 1_000,
                end: 10_000,
                ctx: local(),
            },
            OperatorRow::Context {
                start: 50_000,
                end: 60_000,
                ctx: local(),
            },
            OperatorRow::Context {
                start: 20_000,
                end: 20_000,
                ctx: local(),
            },
            OperatorRow::Switch {
                at: 9_999,
                from: local(),
                to: Ctx::Elsewhere,
                reason: Reason::Session,
            },
            OperatorRow::Switch {
                at: 50_000,
                from: local(),
                to: Ctx::Elsewhere,
                reason: Reason::Session,
            },
            OperatorRow::Recovery {
                start: 30_000,
                end: 25_000,
            },
        ];
        let data = envelope_stored(history(), &window(), &stored(rows));
        assert_eq!(
            data["operator"],
            json!({"contexts": [], "switches": [], "recovery": [], "away": [], "since": null})
        );
    }

    #[test]
    fn should_order_rows_by_time_when_they_arrive_unsorted() {
        let rows = vec![
            OperatorRow::Recovery {
                start: 30_000,
                end: 31_000,
            },
            OperatorRow::Recovery {
                start: 20_000,
                end: 21_000,
            },
        ];
        let data = envelope_stored(history(), &window(), &stored(rows));
        assert_eq!(
            data["operator"]["recovery"],
            json!([[10_000, 1_000], [20_000, 1_000]])
        );
    }

    #[test]
    fn should_not_repeat_a_live_row_when_it_is_already_stored() {
        let row = OperatorRow::Recovery {
            start: 20_000,
            end: 21_000,
        };
        let tail = OperatorRow::Away {
            start: 40_000,
            end: 45_000,
        };
        let merged = stored(vec![row.clone()]).with_live_operator(vec![row, tail.clone()]);
        assert_eq!(merged.operator.len(), 2);
        assert!(merged.operator.contains(&tail));
    }

    #[test]
    fn should_send_since_as_an_offset_from_the_window_start_when_rows_exist() {
        let early = Stored {
            operator_since: Some(4_000),
            ..Default::default()
        };
        let data = envelope_stored(history(), &window(), &early);
        assert_eq!(data["operator"]["since"], json!(-6_000));
        let late = Stored {
            operator_since: Some(30_000),
            ..Default::default()
        };
        let data = envelope_stored(history(), &window(), &late);
        assert_eq!(data["operator"]["since"], json!(20_000));
    }

    #[test]
    fn should_move_since_to_the_earliest_live_row_when_live_rows_predate_the_stored_ones() {
        let base = Stored {
            operator_since: Some(30_000),
            ..Default::default()
        };
        let merged = base.with_live_operator(vec![
            OperatorRow::Away {
                start: 40_000,
                end: 45_000,
            },
            OperatorRow::Switch {
                at: 25_000,
                from: local(),
                to: Ctx::Elsewhere,
                reason: Reason::Session,
            },
        ]);
        assert_eq!(merged.operator_since, Some(25_000));
    }

    #[test]
    fn should_take_since_from_live_rows_when_nothing_is_stored() {
        let merged = Stored::default().with_live_operator(vec![OperatorRow::Recovery {
            start: 12_000,
            end: 13_000,
        }]);
        assert_eq!(merged.operator_since, Some(12_000));
        assert_eq!(
            Stored::default()
                .with_live_operator(Vec::new())
                .operator_since,
            None
        );
    }

    use switchboard::history::Edge;

    fn attach(pid: i32, window: u32, page: &str, session: Option<&str>) -> Edge {
        Edge::ReaderAttach {
            pid,
            starttime: 1,
            window,
            resource: page.into(),
            title: format!("T {page}"),
            agent: session.map(|_| "claude".into()),
            session: session.map(String::from),
        }
    }

    fn readers(edges: Vec<(i64, Edge)>, now: i64) -> serde_json::Value {
        switchboard::view::readers_json(&edges, &window(), now)
    }

    #[test]
    fn should_build_a_reader_span_for_each_attachment_when_edges_fall_inside_the_window() {
        let edges = vec![
            (12_000, attach(7, 1, "/a.md", Some("sa"))),
            (15_000, attach(7, 2, "/b.md", Some("sb"))),
            (18_000, Edge::ReaderDetach { pid: 7 }),
        ];
        assert_eq!(
            readers(edges, 100_000),
            json!([
                {"start": 2_000, "end": 5_000, "pid": 7, "window": 1, "resource": "/a.md", "title": "T /a.md", "session_id": "sa"},
                {"start": 5_000, "end": 8_000, "pid": 7, "window": 2, "resource": "/b.md", "title": "T /b.md", "session_id": "sb"},
            ])
        );
    }

    #[test]
    fn should_clip_a_reader_span_to_the_window_when_it_began_before_and_is_still_held() {
        let edges = vec![(5_000, attach(7, 1, "/a.md", Some("sa")))];
        let past = readers(edges.clone(), 100_000);
        assert_eq!(past[0]["start"], 0);
        assert_eq!(past[0]["end"], 40_000);
        let live = readers(edges, 30_000);
        assert_eq!(live[0]["end"], serde_json::Value::Null);
    }

    #[test]
    fn should_keep_readers_of_two_pids_apart_when_their_spans_overlap() {
        let edges = vec![
            (12_000, attach(7, 1, "/a.md", Some("sa"))),
            (13_000, attach(8, 1, "/c.md", Some("sc"))),
            (14_000, Edge::ReaderDetach { pid: 7 }),
            (16_000, Edge::ReaderDetach { pid: 8 }),
        ];
        let spans = readers(edges, 100_000);
        let got: Vec<_> = spans
            .as_array()
            .unwrap()
            .iter()
            .map(|s| {
                (
                    s["pid"].as_i64().unwrap(),
                    s["start"].as_i64().unwrap(),
                    s["end"].as_i64().unwrap(),
                )
            })
            .collect();
        assert_eq!(got, [(7, 2_000, 4_000), (8, 3_000, 6_000)]);
    }

    #[test]
    fn should_leave_out_a_reader_span_when_the_attachment_names_no_session_or_ends_before_the_window()
     {
        let edges = vec![
            (1_000, attach(7, 1, "/a.md", Some("sa"))),
            (2_000, Edge::ReaderDetach { pid: 7 }),
            (12_000, attach(8, 1, "/n.md", None)),
            (13_000, Edge::ReaderDetach { pid: 8 }),
        ];
        assert_eq!(readers(edges, 100_000), json!([]));
    }

    #[test]
    fn should_add_a_readers_list_to_the_timeline_when_the_feature_is_on() {
        let stored = Stored {
            readers: vec![(12_000, attach(7, 1, "/a.md", Some("sa")))],
            ..Default::default()
        };
        let data = envelope_stored(history(), &window(), &stored);
        assert_eq!(data["readers"][0]["session_id"], "sa");
        assert_eq!(data["readers"][0]["end"], 40_000);
        let empty = envelope_stored(history(), &window(), &Stored::default());
        assert_eq!(empty["readers"], json!([]));
    }

    #[test]
    fn should_not_repeat_a_live_reader_edge_when_it_is_already_stored() {
        let stored_edge = (12_000, attach(7, 1, "/a.md", Some("sa")));
        let tail = (14_000, Edge::ReaderDetach { pid: 7 });
        let merged = Stored {
            readers: vec![stored_edge.clone()],
            ..Default::default()
        }
        .with_live_readers(vec![tail.clone(), stored_edge.clone()]);
        assert_eq!(merged.readers, vec![stored_edge, tail]);
    }
}
