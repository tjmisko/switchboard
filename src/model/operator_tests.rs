use super::*;
use crate::federation::RemoteKey;

const BASE: i64 = 1_800_000_000_000;

fn secs(s: i64) -> i64 {
    BASE + s * 1000
}

fn mmss(m: i64, s: i64) -> i64 {
    secs(m * 60 + s)
}

fn local(serial: u64) -> Who {
    Who::Local(AgentKey::Reported { serial })
}

fn remote() -> Who {
    Who::Remote(RemoteKey {
        host: "far".into(),
        boot: "b".into(),
        pid: 7,
        starttime: 9,
    })
}

fn session(who: &Who) -> Ctx {
    Ctx::Session(who.clone())
}

fn project(path: &str) -> Ctx {
    Ctx::Project(PathBuf::from(path))
}

fn focus_of(who: &Who) -> Focus {
    match who {
        Who::Local(key) => Focus::Local(*key),
        Who::Remote(key) => Focus::Remote(key.clone()),
    }
}

fn s() -> Who {
    local(1)
}

fn c() -> Who {
    local(2)
}

fn s2() -> Who {
    local(3)
}

struct Rig {
    op: Operator,
    rows: Vec<OperatorRow>,
}

impl Rig {
    fn new() -> Self {
        Self::with(OperatorRules::default())
    }

    fn with(rules: OperatorRules) -> Self {
        let mut rig = Rig {
            op: Operator::new(rules),
            rows: Vec::new(),
        };
        let known = |who, session: &str, project: &str| Known {
            who,
            session: Some(session.into()),
            project: Some(project.into()),
        };
        rig.step(
            BASE,
            OperatorInput::Directory(vec![
                known(s(), "sess-s", "/p/switchboard"),
                known(s2(), "sess-s2", "/p/switchboard"),
                known(c(), "sess-c", "/p/commodore"),
            ]),
        );
        rig
    }

    fn step(&mut self, at: i64, input: OperatorInput) {
        self.op.step(at, input, &mut self.rows);
    }

    fn focus(&mut self, at: i64, who: &Who) {
        self.step(at, OperatorInput::AgentFocus(focus_of(who)));
    }

    fn blur(&mut self, at: i64) {
        self.step(at, OperatorInput::AgentFocus(Focus::None));
    }

    fn editor(&mut self, at: i64, path: &str) {
        self.step(
            at,
            OperatorInput::Window {
                pid: 900,
                project: Some(path.into()),
            },
        );
    }

    fn window(&mut self, at: i64, pid: i32) {
        self.step(at, OperatorInput::Window { pid, project: None });
    }

    fn input(&mut self, at: i64, active: bool) {
        self.step(at, OperatorInput::Input { active });
    }

    fn submit(&mut self, at: i64, who: &Who) {
        self.step(at, OperatorInput::Submit(who.clone()));
    }

    fn tick(&mut self, at: i64) {
        self.op.tick(at, &mut self.rows);
    }

    fn visit(&mut self, start: i64, end: i64, who: &Who) {
        self.focus(start, who);
        self.blur(end);
    }

    fn switches(&self) -> Vec<(i64, Ctx, Ctx, Reason)> {
        self.rows
            .iter()
            .filter_map(|row| match row {
                OperatorRow::Switch {
                    at,
                    from,
                    to,
                    reason,
                } => Some((*at, from.clone(), to.clone(), *reason)),
                _ => None,
            })
            .collect()
    }

    fn recoveries(&self) -> Vec<(i64, i64)> {
        self.rows
            .iter()
            .filter_map(|row| match row {
                OperatorRow::Recovery { start, end } => Some((*start, *end)),
                _ => None,
            })
            .collect()
    }

    fn aways(&self) -> Vec<(i64, i64)> {
        self.rows
            .iter()
            .filter_map(|row| match row {
                OperatorRow::Away { start, end } => Some((*start, *end)),
                _ => None,
            })
            .collect()
    }
}

fn fixture() -> Vec<(i64, i64, Who)> {
    vec![
        (mmss(0, 18), mmss(2, 10), s()),
        (mmss(2, 11), mmss(2, 46), s()),
        (mmss(2, 46), mmss(3, 31), c()),
        (mmss(3, 31), mmss(4, 10), s()),
        (mmss(4, 20), mmss(6, 21), s()),
        (mmss(6, 22), mmss(6, 29), s()),
        (mmss(6, 29), mmss(7, 17), s()),
        (mmss(7, 20), mmss(8, 5), s()),
        (mmss(8, 7), mmss(8, 27), s()),
        (mmss(8, 41), mmss(9, 41), s()),
        (mmss(9, 56), mmss(11, 58), s()),
        (mmss(11, 58), mmss(11, 59), c()),
    ]
}

fn play(rig: &mut Rig, visits: &[(i64, i64, Who)]) {
    for (start, end, who) in visits {
        rig.visit(*start, *end, who);
    }
}

#[test]
fn should_count_two_switches_when_the_user_visits_another_session_and_comes_back() {
    let mut rig = Rig::new();
    play(&mut rig, &fixture());
    rig.tick(mmss(12, 0));
    assert_eq!(
        rig.switches(),
        vec![
            (mmss(2, 46), session(&s()), session(&c()), Reason::Session),
            (mmss(3, 31), session(&c()), session(&s()), Reason::Session),
        ]
    );
}

#[test]
fn should_count_the_last_visit_when_an_open_ended_visit_reaches_the_engage_floor() {
    let mut rig = Rig::new();
    let mut visits = fixture();
    visits.pop();
    play(&mut rig, &visits);
    rig.focus(mmss(11, 58), &c());
    rig.tick(mmss(12, 0));
    assert_eq!(rig.switches().len(), 3);
    assert_eq!(rig.switches()[2].0, mmss(11, 58));
}

#[test]
fn should_not_count_a_switch_when_the_same_session_is_refocused_after_a_browser_visit() {
    let mut rig = Rig::new();
    rig.visit(secs(0), secs(60), &s());
    rig.window(secs(60), 5);
    rig.visit(secs(100), secs(200), &s());
    rig.tick(secs(200));
    assert!(rig.switches().is_empty());
}

#[test]
fn should_not_count_a_switch_when_the_same_session_re_arrives_with_no_gap() {
    let mut rig = Rig::new();
    rig.visit(secs(0), secs(30), &s());
    rig.visit(secs(30), secs(60), &s());
    rig.tick(secs(60));
    assert!(rig.switches().is_empty());
}

#[test]
fn should_not_count_a_switch_when_a_visit_is_shorter_than_the_engage_floor_and_has_no_input() {
    let mut rig = Rig::new();
    rig.visit(secs(0), secs(60), &s());
    rig.visit(secs(60), secs(60) + 1900, &c());
    rig.visit(secs(62), secs(120), &s());
    rig.tick(secs(120));
    assert!(rig.switches().is_empty());
    assert!(rig.recoveries().is_empty());
}

#[test]
fn should_count_a_switch_when_a_short_visit_has_input() {
    let mut rig = Rig::new();
    rig.visit(secs(0), secs(50), &s());
    rig.input(secs(50), false);
    rig.focus(secs(60), &c());
    rig.input(secs(60) + 500, true);
    rig.focus(secs(61), &s());
    assert_eq!(
        rig.switches(),
        vec![(secs(60), session(&s()), session(&c()), Reason::Session)]
    );
}

#[test]
fn should_count_a_switch_when_a_short_visit_has_a_submit() {
    let mut rig = Rig::new();
    rig.visit(secs(0), secs(60), &s());
    rig.focus(secs(70), &c());
    rig.submit(secs(70) + 500, &c());
    rig.focus(secs(71), &s());
    assert_eq!(
        rig.switches(),
        vec![(secs(70), session(&s()), session(&c()), Reason::Session)]
    );
}

#[test]
fn should_not_count_a_short_visit_when_its_submit_happened_outside_the_visit() {
    let mut rig = Rig::new();
    rig.visit(secs(0), secs(60), &s());
    rig.submit(secs(30), &c());
    rig.visit(secs(70), secs(71), &c());
    rig.tick(secs(100));
    assert!(rig.switches().is_empty());
}

#[test]
fn should_count_a_switch_when_moving_between_two_sessions_of_the_same_project() {
    let mut rig = Rig::new();
    rig.visit(secs(0), secs(30), &s());
    rig.visit(secs(30), secs(60), &s2());
    rig.tick(secs(60));
    assert_eq!(
        rig.switches(),
        vec![(secs(30), session(&s()), session(&s2()), Reason::Session)]
    );
}

#[test]
fn should_not_count_a_switch_when_moving_from_a_session_to_an_editor_in_the_same_project() {
    let mut rig = Rig::new();
    rig.visit(secs(0), secs(30), &s());
    rig.editor(secs(30), "/p/switchboard");
    rig.tick(secs(90));
    assert!(rig.switches().is_empty());
}

#[test]
fn should_count_a_switch_when_moving_to_an_editor_in_a_different_project() {
    let mut rig = Rig::new();
    rig.visit(secs(0), secs(30), &s());
    rig.editor(secs(30), "/p/other");
    rig.tick(secs(90));
    assert_eq!(
        rig.switches(),
        vec![(
            secs(30),
            session(&s()),
            project("/p/other"),
            Reason::Project
        )]
    );
}

#[test]
fn should_narrow_a_project_anchor_to_a_session_when_the_session_is_engaged_next() {
    let mut rig = Rig::new();
    rig.editor(secs(0), "/p/switchboard");
    rig.focus(secs(30), &s());
    rig.focus(secs(60), &s2());
    rig.tick(secs(90));
    assert_eq!(
        rig.switches(),
        vec![(secs(60), session(&s()), session(&s2()), Reason::Session)]
    );
}

#[test]
fn should_not_widen_a_session_anchor_to_the_project_when_an_editor_is_engaged() {
    let mut rig = Rig::new();
    rig.focus(secs(0), &s());
    rig.editor(secs(30), "/p/switchboard");
    rig.focus(secs(60), &s2());
    rig.tick(secs(90));
    assert_eq!(
        rig.switches(),
        vec![(secs(60), session(&s()), session(&s2()), Reason::Session)]
    );
}

#[test]
fn should_count_a_resumed_switch_when_returning_after_more_than_the_excursion_limit() {
    let mut rig = Rig::new();
    rig.visit(secs(0), secs(60), &s());
    rig.visit(secs(60 + 601), secs(800), &s());
    rig.tick(secs(800));
    assert_eq!(
        rig.switches(),
        vec![(secs(661), session(&s()), session(&s()), Reason::Resumed)]
    );
}

#[test]
fn should_not_count_a_switch_when_returning_before_the_excursion_limit() {
    let mut rig = Rig::new();
    rig.visit(secs(0), secs(60), &s());
    rig.visit(secs(60 + 600), secs(800), &s());
    rig.visit(secs(800), secs(900), &s());
    rig.tick(secs(900));
    assert!(rig.switches().is_empty());
}

#[test]
fn should_measure_the_excursion_from_the_last_focus_when_a_short_glance_came_in_between() {
    let mut rig = Rig::new();
    rig.visit(secs(0), secs(60), &s());
    rig.visit(secs(500), secs(501), &s());
    rig.visit(secs(1000), secs(1100), &s());
    rig.tick(secs(1100));
    assert!(rig.switches().is_empty());
}

#[test]
fn should_treat_a_reader_attached_to_a_session_as_that_session() {
    let mut rig = Rig::new();
    rig.step(
        secs(0),
        OperatorInput::ReaderAttach {
            pid: 77,
            session: Some("sess-s".into()),
        },
    );
    rig.visit(secs(0), secs(30), &s());
    rig.window(secs(30), 77);
    rig.tick(secs(90));
    assert!(rig.switches().is_empty());
    let tail = rig.op.open_tail(secs(90));
    assert!(tail.contains(&OperatorRow::Context {
        start: secs(30),
        end: secs(90),
        ctx: session(&s())
    }));
}

#[test]
fn should_take_the_reader_session_at_once_when_it_attaches_after_a_startup_window_context() {
    let mut rig = Rig::new();
    rig.window(secs(0), 77);
    rig.step(
        secs(3),
        OperatorInput::ReaderAttach {
            pid: 77,
            session: Some("sess-s".into()),
        },
    );
    rig.tick(secs(60));
    let tail = rig.op.open_tail(secs(60));
    assert!(tail.contains(&OperatorRow::Context {
        start: secs(3),
        end: secs(60),
        ctx: session(&s())
    }));
    assert!(!tail.iter().any(|row| matches!(
        row,
        OperatorRow::Context {
            ctx: Ctx::Elsewhere,
            ..
        }
    )));
}

#[test]
fn should_treat_an_unattached_reader_as_elsewhere() {
    let mut rig = Rig::new();
    rig.visit(secs(0), secs(30), &s());
    rig.window(secs(30), 77);
    rig.tick(secs(900));
    assert!(rig.switches().is_empty());
    let tail = rig.op.open_tail(secs(900));
    assert!(tail.contains(&OperatorRow::Context {
        start: secs(30),
        end: secs(900),
        ctx: Ctx::Elsewhere
    }));
}

#[test]
fn should_count_a_switch_when_a_reader_attached_to_another_session_is_engaged() {
    let mut rig = Rig::new();
    rig.visit(secs(0), secs(30), &s());
    rig.step(
        secs(30),
        OperatorInput::ReaderAttach {
            pid: 77,
            session: Some("sess-c".into()),
        },
    );
    rig.window(secs(30), 77);
    rig.tick(secs(90));
    assert_eq!(
        rig.switches(),
        vec![(secs(30), session(&s()), session(&c()), Reason::Session)]
    );
}

#[test]
fn should_follow_a_reader_to_elsewhere_when_it_detaches_while_focused() {
    let mut rig = Rig::new();
    rig.visit(secs(0), secs(30), &s());
    rig.step(
        secs(30),
        OperatorInput::ReaderAttach {
            pid: 77,
            session: Some("sess-c".into()),
        },
    );
    rig.window(secs(30), 77);
    rig.step(secs(40), OperatorInput::ReaderDetach { pid: 77 });
    rig.tick(secs(400));
    assert_eq!(rig.switches().len(), 1);
    let tail = rig.op.open_tail(secs(400));
    assert!(tail.contains(&OperatorRow::Context {
        start: secs(40),
        end: secs(400),
        ctx: Ctx::Elsewhere
    }));
}

#[test]
fn should_not_count_a_switch_when_focus_moves_between_a_reader_window_and_its_own_session() {
    let mut rig = Rig::new();
    rig.step(
        secs(0),
        OperatorInput::ReaderAttach {
            pid: 77,
            session: Some("sess-s".into()),
        },
    );
    rig.visit(secs(0), secs(30), &s());
    rig.window(secs(30), 77);
    rig.focus(secs(90), &s());
    rig.blur(secs(150));
    rig.window(secs(150), 77);
    rig.tick(secs(300));
    assert!(rig.switches().is_empty());
}

#[test]
fn should_count_a_switch_when_focus_moves_from_a_reader_of_one_session_to_another_agent() {
    let mut rig = Rig::new();
    rig.step(
        secs(0),
        OperatorInput::ReaderAttach {
            pid: 77,
            session: Some("sess-s".into()),
        },
    );
    rig.window(secs(0), 77);
    rig.focus(secs(60), &c());
    rig.tick(secs(200));
    assert_eq!(
        rig.switches(),
        vec![(secs(60), session(&s()), session(&c()), Reason::Session)]
    );
}

#[test]
fn should_never_count_the_first_engagement() {
    let mut rig = Rig::new();
    rig.visit(secs(0), secs(60), &s());
    rig.tick(secs(60));
    assert!(rig.switches().is_empty());
    let mut rig = Rig::new();
    rig.visit(secs(5), secs(6), &s());
    rig.visit(secs(100), secs(160), &c());
    rig.tick(secs(200));
    assert!(rig.switches().is_empty());
}

#[test]
fn should_end_recovery_at_the_first_submit_to_the_target_session() {
    let mut rig = Rig::new();
    rig.visit(secs(0), secs(60), &s());
    rig.focus(secs(60), &c());
    rig.submit(secs(75), &s());
    rig.submit(secs(80), &c());
    assert_eq!(rig.recoveries(), vec![(secs(60), secs(80))]);
}

#[test]
fn should_charge_full_recovery_when_the_target_is_a_project() {
    let mut rig = Rig::new();
    rig.visit(secs(0), secs(60), &s());
    rig.editor(secs(60), "/p/other");
    rig.tick(secs(70));
    assert!(rig.recoveries().is_empty());
    rig.tick(secs(200));
    assert_eq!(rig.recoveries(), vec![(secs(60), secs(120))]);
}

#[test]
fn should_close_recovery_on_tick_when_no_event_arrives_after_it_ran_out() {
    let mut rig = Rig::new();
    rig.visit(secs(0), secs(60), &s());
    rig.focus(secs(60), &c());
    rig.tick(secs(119));
    assert!(rig.recoveries().is_empty());
    assert_eq!(
        rig.op.open_tail(secs(119)).last(),
        Some(&OperatorRow::Recovery {
            start: secs(60),
            end: secs(119)
        })
    );
    rig.tick(secs(121));
    assert_eq!(rig.recoveries(), vec![(secs(60), secs(120))]);
}

#[test]
fn should_end_the_earlier_recovery_when_a_second_switch_starts_inside_it() {
    let mut rig = Rig::new();
    rig.visit(secs(0), secs(60), &s());
    rig.visit(secs(60), secs(70), &c());
    rig.focus(secs(70), &s2());
    rig.submit(secs(80), &s2());
    assert_eq!(
        rig.recoveries(),
        vec![(secs(60), secs(70)), (secs(70), secs(80))]
    );
}

#[test]
fn should_mark_away_after_two_minutes_without_input() {
    let mut rig = Rig::new();
    rig.input(secs(0), false);
    rig.input(secs(600), true);
    assert_eq!(rig.aways(), vec![(secs(120), secs(600))]);
}

#[test]
fn should_not_mark_away_when_input_resumes_before_the_limit() {
    let mut rig = Rig::new();
    rig.input(secs(0), false);
    rig.input(secs(119), true);
    assert!(rig.aways().is_empty());
}

#[test]
fn should_show_open_away_in_the_tail_when_the_user_is_still_away() {
    let mut rig = Rig::new();
    rig.input(secs(0), false);
    let away = |at| {
        rig.op
            .open_tail(secs(at))
            .into_iter()
            .filter(|row| matches!(row, OperatorRow::Away { .. }))
            .collect::<Vec<_>>()
    };
    assert!(away(100).is_empty());
    assert_eq!(
        away(300),
        vec![OperatorRow::Away {
            start: secs(120),
            end: secs(300)
        }]
    );
}

#[test]
fn should_not_mark_away_when_there_are_no_input_edges_at_all() {
    let mut rig = Rig::new();
    rig.visit(secs(0), secs(60), &s());
    rig.tick(secs(3 * 3600));
    assert!(rig.aways().is_empty());
    assert!(
        rig.op
            .open_tail(secs(3 * 3600))
            .iter()
            .all(|row| !matches!(row, OperatorRow::Away { .. }))
    );
}

#[test]
fn should_treat_remote_sessions_like_local_sessions() {
    let mut rig = Rig::new();
    rig.visit(secs(0), secs(60), &s());
    rig.focus(secs(60), &remote());
    rig.submit(secs(70), &remote());
    rig.focus(secs(100), &s());
    rig.tick(secs(200));
    assert_eq!(
        rig.switches(),
        vec![
            (secs(60), session(&s()), session(&remote()), Reason::Session),
            (
                secs(100),
                session(&remote()),
                session(&s()),
                Reason::Session
            ),
        ]
    );
    assert_eq!(rig.recoveries()[0], (secs(60), secs(70)));
}

#[test]
fn should_emit_each_row_exactly_once_when_the_same_input_is_stepped_and_ticked() {
    let mut rig = Rig::new();
    play(&mut rig, &fixture());
    for at in (0..13 * 60).step_by(20) {
        rig.tick(secs(at));
    }
    rig.tick(secs(13 * 60));
    let before = rig.rows.len();
    rig.tick(secs(13 * 60));
    rig.tick(secs(14 * 60));
    assert_eq!(rig.rows.len(), before);
    for (i, row) in rig.rows.iter().enumerate() {
        assert!(!rig.rows[..i].contains(row), "{row:?} emitted twice");
    }
}

fn sorted(rows: &[OperatorRow]) -> Vec<String> {
    let mut lines: Vec<String> = rows.iter().map(|row| format!("{row:?}")).collect();
    lines.sort();
    lines
}

#[test]
fn should_give_the_same_rows_when_events_are_replayed_as_when_stepped_live() {
    let events: Vec<(i64, OperatorInput)> = {
        let mut list = vec![
            (secs(10), OperatorInput::Input { active: false }),
            (mmss(5, 0), OperatorInput::Input { active: true }),
            (mmss(6, 0), OperatorInput::Submit(c())),
            (
                mmss(8, 0),
                OperatorInput::Window {
                    pid: 900,
                    project: Some("/p/other".into()),
                },
            ),
            (mmss(8, 30), OperatorInput::AgentFocus(Focus::None)),
        ];
        for (start, end, who) in fixture() {
            list.push((start, OperatorInput::AgentFocus(focus_of(&who))));
            list.push((end, OperatorInput::AgentFocus(Focus::None)));
        }
        list.sort_by_key(|(at, _)| *at);
        list
    };
    let mut live = Rig::new();
    let mut replay = Rig::new();
    let mut next_tick = BASE;
    for (at, input) in events.clone() {
        while next_tick < at {
            live.tick(next_tick);
            next_tick += 20_000;
        }
        live.step(at, input);
    }
    live.tick(mmss(20, 0));
    for (at, input) in events {
        replay.step(at, input);
    }
    replay.tick(mmss(20, 0));
    assert_eq!(sorted(&live.rows), sorted(&replay.rows));
    assert!(!live.switches().is_empty());
}

#[test]
fn should_not_move_the_clock_back_when_an_event_arrives_with_an_older_time() {
    let mut rig = Rig::new();
    rig.visit(secs(0), secs(60), &s());
    rig.focus(secs(100), &c());
    rig.submit(secs(90), &c());
    rig.tick(secs(200));
    assert_eq!(
        rig.switches(),
        vec![(secs(100), session(&s()), session(&c()), Reason::Session)]
    );
    assert!(rig.recoveries().is_empty());
}

#[test]
fn should_backdate_away_to_the_stamped_idle_edge_when_events_were_stepped_after_it() {
    let mut rig = Rig::new();
    rig.visit(secs(0), secs(60), &s());
    rig.input(secs(55), false);
    rig.input(secs(400), true);
    assert_eq!(rig.aways(), vec![(secs(175), secs(400))]);
}

#[test]
fn should_make_an_editor_in_a_project_its_own_context_when_no_agent_is_focused() {
    let mut rig = Rig::new();
    rig.editor(secs(0), "/p/other");
    rig.tick(secs(10));
    assert_eq!(
        rig.op.open_tail(secs(10)),
        vec![OperatorRow::Context {
            start: secs(0),
            end: secs(10),
            ctx: project("/p/other")
        }]
    );
}

#[test]
fn should_forget_a_stale_window_when_an_agent_takes_focus_and_then_loses_it() {
    let mut rig = Rig::new();
    rig.editor(secs(0), "/p/other");
    rig.focus(secs(30), &s());
    rig.blur(secs(60));
    rig.tick(secs(100));
    let tail = rig.op.open_tail(secs(100));
    assert!(tail.contains(&OperatorRow::Context {
        start: secs(60),
        end: secs(100),
        ctx: Ctx::Elsewhere
    }));
}

#[test]
fn should_agree_with_the_frontend_when_replaying_its_session_only_cases() {
    type Case = (
        &'static str,
        Vec<(i64, i64, Who)>,
        Option<(i64, Who)>,
        Vec<(i64, Ctx, Ctx, Reason)>,
    );
    let open_ended = [
        "open-ended visit at the floor",
        "open-ended visit under the floor",
    ];
    let (a, b) = (s(), c());
    let cases: Vec<Case> = vec![
        (
            "a6 fixture",
            fixture(),
            None,
            vec![
                (mmss(2, 46), session(&s()), session(&c()), Reason::Session),
                (mmss(3, 31), session(&c()), session(&s()), Reason::Session),
            ],
        ),
        (
            "refocus after a gap",
            vec![
                (secs(0), secs(60), a.clone()),
                (secs(120), secs(200), a.clone()),
            ],
            None,
            vec![],
        ),
        (
            "short visit",
            vec![
                (secs(0), secs(60), a.clone()),
                (secs(60), secs(60) + 1900, b.clone()),
                (secs(100), secs(160), a.clone()),
            ],
            None,
            vec![],
        ),
        (
            "short visit with a submit",
            vec![
                (secs(0), secs(60), a.clone()),
                (secs(70), secs(71), b.clone()),
            ],
            Some((secs(70) + 500, b.clone())),
            vec![(secs(70), session(&a), session(&b), Reason::Session)],
        ),
        (
            "resumed after more than ten minutes",
            vec![
                (secs(0), secs(60), a.clone()),
                (secs(661), secs(800), a.clone()),
            ],
            None,
            vec![(secs(661), session(&a), session(&a), Reason::Resumed)],
        ),
        (
            "back after exactly ten minutes",
            vec![
                (secs(0), secs(60), a.clone()),
                (secs(660), secs(800), a.clone()),
            ],
            None,
            vec![],
        ),
        (
            "open-ended visit at the floor",
            vec![
                (secs(0), secs(60), a.clone()),
                (secs(100), secs(102), b.clone()),
            ],
            None,
            vec![(secs(100), session(&a), session(&b), Reason::Session)],
        ),
        (
            "open-ended visit under the floor",
            vec![
                (secs(0), secs(60), a.clone()),
                (secs(100), secs(101), b.clone()),
            ],
            None,
            vec![],
        ),
        (
            "interleaved sessions",
            vec![
                (secs(0), secs(60), a.clone()),
                (secs(100), secs(160), b.clone()),
                (secs(200), secs(260), a.clone()),
            ],
            None,
            vec![
                (secs(100), session(&a), session(&b), Reason::Session),
                (secs(200), session(&b), session(&a), Reason::Session),
            ],
        ),
    ];
    for (name, visits, submit, expected) in cases {
        let mut rig = Rig::new();
        let mut events: Vec<(i64, OperatorInput)> = Vec::new();
        for (start, end, who) in &visits {
            events.push((*start, OperatorInput::AgentFocus(focus_of(who))));
            events.push((*end, OperatorInput::AgentFocus(Focus::None)));
        }
        if let Some((at, who)) = submit {
            events.push((at, OperatorInput::Submit(who)));
        }
        events.sort_by_key(|(at, _)| *at);
        let end = events.last().map(|(at, _)| *at).unwrap_or(BASE);
        let open_last = open_ended.contains(&name);
        for (at, input) in events {
            if open_last && at == end && matches!(input, OperatorInput::AgentFocus(Focus::None)) {
                continue;
            }
            rig.step(at, input);
        }
        rig.tick(end);
        assert_eq!(rig.switches(), expected, "{name}");
    }
}

#[test]
#[ignore]
fn should_step_a_hundred_thousand_events_when_timing_the_hot_path() {
    let mut rig = Rig::new();
    let who = [s(), c(), s2()];
    let started = std::time::Instant::now();
    let mut at = BASE;
    for i in 0..100_000usize {
        at += 700;
        let input = match i % 5 {
            0 => OperatorInput::AgentFocus(focus_of(&who[(i / 5) % 3])),
            1 => OperatorInput::Input {
                active: i % 10 == 1,
            },
            2 => OperatorInput::Window {
                pid: 900,
                project: Some("/p/other".into()),
            },
            3 => OperatorInput::Submit(who[(i / 5) % 3].clone()),
            _ => OperatorInput::AgentFocus(Focus::None),
        };
        rig.rows.clear();
        rig.step(at, input);
    }
    let per_event = started.elapsed() / 100_000;
    eprintln!("operator step: {per_event:?} per event");
    assert!(
        per_event < std::time::Duration::from_micros(100),
        "{per_event:?}"
    );
}

const DAY: i64 = 86_400;

#[test]
fn should_never_count_the_first_engagement_of_a_new_local_day() {
    let mut rig = Rig::new();
    rig.visit(secs(0), secs(60), &s());
    rig.visit(secs(DAY + 100), secs(DAY + 200), &c());
    rig.visit(secs(DAY + 300), secs(DAY + 400), &s());
    rig.tick(secs(DAY + 400));
    assert_eq!(
        rig.switches(),
        vec![(
            secs(DAY + 300),
            session(&c()),
            session(&s()),
            Reason::Session
        )]
    );
}

#[test]
fn should_not_count_a_resumed_switch_when_the_same_session_returns_on_a_new_local_day() {
    let mut rig = Rig::new();
    rig.visit(secs(0), secs(60), &s());
    rig.visit(secs(DAY + 100), secs(DAY + 200), &s());
    rig.tick(secs(DAY + 200));
    assert!(rig.switches().is_empty());
}

#[test]
fn should_split_days_at_local_midnight_when_the_offset_is_not_zero() {
    let rules = OperatorRules {
        utc_offset_ms: -9 * 3_600_000,
        ..OperatorRules::default()
    };
    let mut rig = Rig::with(rules);
    rig.visit(secs(0), secs(60), &s());
    rig.visit(secs(2 * 3600), secs(2 * 3600 + 60), &c());
    rig.tick(secs(2 * 3600 + 60));
    assert!(rig.switches().is_empty());
    let mut same_day = Rig::new();
    same_day.visit(secs(0), secs(60), &s());
    same_day.visit(secs(2 * 3600), secs(2 * 3600 + 60), &c());
    same_day.tick(secs(2 * 3600 + 60));
    assert_eq!(same_day.switches().len(), 1);
}
