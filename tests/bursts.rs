use switchboard::model::bursts::{Call, Entry, Mark, Segment, segment};

const MIN: i64 = 60_000;

fn at(minutes: i64, mark: Mark) -> Entry {
    Entry {
        at: minutes * MIN,
        mark,
    }
}

fn secs(seconds: i64, mark: Mark) -> Entry {
    Entry {
        at: seconds * 1_000,
        mark,
    }
}

fn closed(start: i64, end: i64) -> Segment {
    Segment {
        start: start * MIN,
        end: Some(end * MIN),
    }
}

fn open(start: i64) -> Segment {
    Segment {
        start: start * MIN,
        end: None,
    }
}

fn bash(id: &str) -> Mark {
    Mark::ToolUse {
        id: id.into(),
        bash: true,
        last: false,
    }
}

fn read(id: &str) -> Mark {
    Mark::ToolUse {
        id: id.into(),
        bash: false,
        last: false,
    }
}

fn result(id: &str) -> Mark {
    Mark::ToolResult {
        id: id.into(),
        background: None,
    }
}

fn backgrounded(id: &str, task: &str) -> Mark {
    Mark::ToolResult {
        id: id.into(),
        background: Some(task.into()),
    }
}

fn done(task: &str) -> Mark {
    Mark::TaskDone { task: task.into() }
}

#[test]
fn should_split_bursts_when_a_message_arrives_hours_after_end_turn() {
    let entries = [
        at(0, Mark::Inbound),
        at(1, Mark::Model),
        at(6, Mark::Model),
        at(12, Mark::TurnEnd),
        at(195, Mark::Inbound),
        at(196, Mark::Model),
        at(201, Mark::TurnEnd),
    ];
    let out = segment(&entries, 600 * MIN);
    assert_eq!(out.bursts, vec![closed(0, 12), closed(195, 201)]);
}

#[test]
fn should_end_the_burst_at_the_handback_result_when_a_subagent_hands_back() {
    let entries = [
        at(0, Mark::Inbound),
        at(
            1,
            Mark::ToolUse {
                id: "h".into(),
                bash: false,
                last: true,
            },
        ),
        at(1, result("h")),
        at(184, Mark::Inbound),
        at(190, Mark::TurnEnd),
    ];
    let out = segment(&entries, 600 * MIN);
    assert_eq!(out.bursts, vec![closed(0, 1), closed(184, 190)]);
}

#[test]
fn should_record_a_tool_wait_when_a_bash_call_runs_thirty_seconds() {
    let entries = [
        secs(0, Mark::Inbound),
        secs(10, bash("a")),
        secs(40, result("a")),
        secs(41, Mark::TurnEnd),
    ];
    let out = segment(&entries, 3_600_000);
    assert_eq!(
        out.waits,
        vec![Segment {
            start: 10_000,
            end: Some(40_000)
        }]
    );
}

#[test]
fn should_not_record_a_tool_wait_when_a_bash_call_runs_twenty_nine_seconds() {
    let entries = [
        secs(0, Mark::Inbound),
        secs(10, bash("a")),
        secs(39, result("a")),
        secs(40, Mark::TurnEnd),
    ];
    assert!(segment(&entries, 3_600_000).waits.is_empty());
}

#[test]
fn should_not_record_a_tool_wait_when_the_slow_tool_is_not_bash() {
    let entries = [
        at(0, Mark::Inbound),
        at(1, read("a")),
        at(5, result("a")),
        at(6, Mark::TurnEnd),
    ];
    assert!(segment(&entries, 60 * MIN).waits.is_empty());
}

#[test]
fn should_keep_the_burst_open_when_a_bash_call_runs_past_the_quiet_cutoff() {
    let entries = [
        at(0, Mark::Inbound),
        at(1, bash("a")),
        at(25, result("a")),
        at(26, Mark::TurnEnd),
    ];
    let out = segment(&entries, 60 * MIN);
    assert_eq!(out.bursts, vec![closed(0, 26)]);
    assert_eq!(out.waits, vec![closed(1, 25)]);
}

#[test]
fn should_wait_on_a_background_task_until_its_notification_when_it_arrives_late_in_the_file() {
    let entries = [
        at(0, Mark::Inbound),
        at(1, bash("a")),
        at(1, backgrounded("a", "t1")),
        at(2, Mark::TurnEnd),
        at(335, Mark::Inbound),
        at(336, Mark::TurnEnd),
        at(11, done("t1")),
    ];
    let out = segment(&entries, 600 * MIN);
    assert_eq!(out.bursts, vec![closed(0, 11), closed(335, 336)]);
    assert_eq!(out.waits, vec![closed(1, 11)]);
}

#[test]
fn should_join_the_foreground_and_background_waits_when_a_call_times_out_into_the_background() {
    let entries = [
        at(0, Mark::Inbound),
        at(1, bash("a")),
        at(11, backgrounded("a", "t1")),
        at(12, Mark::TurnEnd),
        at(30, done("t1")),
        at(30, Mark::Model),
        at(31, Mark::TurnEnd),
    ];
    let out = segment(&entries, 600 * MIN);
    assert_eq!(out.bursts, vec![closed(0, 31)]);
    assert_eq!(out.waits, vec![closed(1, 30)]);
}

#[test]
fn should_union_waits_when_tool_calls_run_in_parallel() {
    let entries = [
        at(0, Mark::Inbound),
        at(1, bash("a")),
        at(2, bash("b")),
        at(5, result("a")),
        at(8, result("b")),
        at(9, bash("c")),
        at(12, result("c")),
        at(13, Mark::TurnEnd),
    ];
    let out = segment(&entries, 60 * MIN);
    assert_eq!(out.waits, vec![closed(1, 8), closed(9, 12)]);
}

#[test]
fn should_stay_active_when_a_turn_goes_quiet_for_nine_minutes_with_no_tool_pending() {
    let entries = [
        at(0, Mark::Inbound),
        at(1, Mark::Model),
        at(10, Mark::Model),
        at(11, Mark::TurnEnd),
    ];
    assert_eq!(segment(&entries, 60 * MIN).bursts, vec![closed(0, 11)]);
}

#[test]
fn should_cut_idle_when_a_turn_goes_quiet_for_eleven_minutes_with_no_tool_pending() {
    let entries = [
        at(0, Mark::Inbound),
        at(1, Mark::Model),
        at(12, Mark::Model),
        at(13, Mark::TurnEnd),
    ];
    assert_eq!(
        segment(&entries, 60 * MIN).bursts,
        vec![closed(0, 1), closed(12, 13)]
    );
}

#[test]
fn should_cut_the_tail_when_a_teammate_goes_silent_after_its_last_send() {
    let entries = [
        at(0, Mark::Inbound),
        at(7, Mark::Model),
        at(14, read("send")),
        at(14, result("send")),
    ];
    assert_eq!(segment(&entries, 240 * MIN).bursts, vec![closed(0, 14)]);
}

#[test]
fn should_leave_the_burst_open_when_the_agent_is_still_working() {
    let entries = [at(0, Mark::Inbound), at(1, Mark::Model)];
    assert_eq!(segment(&entries, 5 * MIN).bursts, vec![open(0)]);
}

#[test]
fn should_report_an_open_wait_when_a_bash_call_is_still_running() {
    let entries = [at(0, Mark::Inbound), at(1, bash("a"))];
    let out = segment(&entries, 20 * MIN);
    assert_eq!(out.bursts, vec![open(0)]);
    assert_eq!(out.waits, vec![open(1)]);
}

#[test]
fn should_keep_the_burst_open_when_the_turn_ended_with_a_background_task_running() {
    let entries = [
        at(0, Mark::Inbound),
        at(1, bash("a")),
        at(1, backgrounded("a", "t1")),
        at(2, Mark::TurnEnd),
    ];
    let out = segment(&entries, 40 * MIN);
    assert_eq!(out.bursts, vec![open(0)]);
    assert_eq!(out.waits, vec![open(1)]);
}

#[test]
fn should_stop_counting_a_call_as_busy_when_its_result_never_arrives_within_an_hour() {
    let entries = [
        at(0, Mark::Inbound),
        at(1, bash("a")),
        at(200, Mark::Inbound),
        at(201, Mark::TurnEnd),
    ];
    let out = segment(&entries, 600 * MIN);
    assert_eq!(out.bursts, vec![closed(0, 1), closed(200, 201)]);
}

#[test]
fn should_stop_counting_a_background_task_as_busy_when_it_never_reports_within_two_hours() {
    let entries = [
        at(0, Mark::Inbound),
        at(1, bash("a")),
        at(1, backgrounded("a", "t1")),
        at(2, Mark::TurnEnd),
        at(300, Mark::Inbound),
        at(301, Mark::TurnEnd),
    ];
    let out = segment(&entries, 600 * MIN);
    assert_eq!(out.bursts, vec![closed(0, 2), closed(300, 301)]);
}

#[test]
fn should_give_the_same_segments_when_entries_arrive_in_any_order() {
    let entries = vec![
        at(0, Mark::Inbound),
        at(1, bash("a")),
        at(1, backgrounded("a", "t1")),
        at(2, Mark::TurnEnd),
        at(11, done("t1")),
        at(335, Mark::Inbound),
        at(336, Mark::TurnEnd),
    ];
    let expected = segment(&entries, 600 * MIN);
    let mut reversed = entries.clone();
    reversed.reverse();
    let mut rotated = entries.clone();
    rotated.rotate_left(3);
    assert_eq!(segment(&reversed, 600 * MIN).bursts, expected.bursts);
    assert_eq!(segment(&rotated, 600 * MIN).waits, expected.waits);
}

#[test]
fn should_keep_one_burst_when_the_next_message_arrives_within_a_minute_of_end_turn() {
    let entries = [
        secs(0, Mark::Inbound),
        secs(30, Mark::TurnEnd),
        secs(30, Mark::Inbound),
        secs(60, Mark::Model),
        secs(80, Mark::TurnEnd),
        secs(139, Mark::Inbound),
        secs(150, Mark::TurnEnd),
    ];
    let out = segment(&entries, 3_600_000);
    assert_eq!(
        out.bursts,
        vec![Segment {
            start: 0,
            end: Some(150_000)
        }]
    );
}

#[test]
fn should_split_bursts_when_a_minute_passes_after_end_turn() {
    let entries = [
        secs(0, Mark::Inbound),
        secs(30, Mark::TurnEnd),
        secs(90, Mark::Inbound),
        secs(100, Mark::TurnEnd),
    ];
    let out = segment(&entries, 3_600_000);
    assert_eq!(
        out.bursts,
        vec![
            Segment {
                start: 0,
                end: Some(30_000)
            },
            Segment {
                start: 90_000,
                end: Some(100_000)
            }
        ]
    );
}

#[test]
fn should_return_nothing_when_there_are_no_entries() {
    let out = segment(&[], 10 * MIN);
    assert!(out.bursts.is_empty() && out.waits.is_empty());
}

#[test]
fn should_extend_an_open_burst_when_an_unrecognized_line_arrives() {
    let entries = [
        at(0, Mark::Inbound),
        at(5, Mark::Activity),
        at(9, Mark::Activity),
    ];
    assert_eq!(segment(&entries, 60 * MIN).bursts, vec![closed(0, 9)]);
}

#[test]
fn should_not_start_a_burst_when_an_unrecognized_line_arrives_while_idle() {
    let entries = [
        at(0, Mark::Inbound),
        at(1, Mark::TurnEnd),
        at(60, Mark::Activity),
        at(120, Mark::Inbound),
        at(121, Mark::TurnEnd),
    ];
    assert_eq!(
        segment(&entries, 600 * MIN).bursts,
        vec![closed(0, 1), closed(120, 121)]
    );
}

#[test]
fn should_not_wait_on_a_background_task_when_its_call_was_not_counted_as_bash() {
    let entries = [
        at(0, Mark::Inbound),
        at(1, read("timer")),
        at(1, backgrounded("timer", "t1")),
        at(2, Mark::TurnEnd),
        at(26, done("t1")),
        at(26, Mark::Model),
        at(27, Mark::TurnEnd),
    ];
    let out = segment(&entries, 600 * MIN);
    assert!(out.waits.is_empty());
    assert_eq!(out.bursts, vec![closed(0, 2), closed(26, 27)]);
}

#[test]
fn should_keep_only_the_current_burst_when_earlier_bursts_have_closed() {
    use switchboard::model::bursts::keep_from;
    let entries = vec![
        at(0, Mark::Inbound),
        at(5, Mark::TurnEnd),
        at(60, Mark::Inbound),
        at(65, Mark::TurnEnd),
        at(200, Mark::Inbound),
        at(201, Mark::Model),
    ];
    assert_eq!(keep_from(&entries, 202 * MIN), Some(200 * MIN));
}

#[test]
fn should_keep_the_burst_of_a_pending_background_task_when_its_notification_has_not_arrived() {
    use switchboard::model::bursts::keep_from;
    let entries = vec![
        at(0, Mark::Inbound),
        at(1, bash("a")),
        at(2, backgrounded("a", "task")),
        at(3, Mark::TurnEnd),
        at(30, Mark::Inbound),
        at(31, Mark::TurnEnd),
    ];
    assert_eq!(keep_from(&entries, 60 * MIN), Some(0));
}

#[test]
fn should_keep_the_burst_of_a_pending_call_when_its_result_has_not_arrived() {
    use switchboard::model::bursts::keep_from;
    let entries = vec![
        at(0, Mark::Inbound),
        at(1, bash("a")),
        at(20, Mark::Inbound),
        at(21, Mark::TurnEnd),
        at(40, Mark::Inbound),
    ];
    assert_eq!(keep_from(&entries, 50 * MIN), Some(0));
}

#[test]
fn should_release_everything_before_the_newest_burst_when_a_pending_task_completes() {
    use switchboard::model::bursts::keep_from;
    let entries = vec![
        at(0, Mark::Inbound),
        at(1, bash("a")),
        at(2, backgrounded("a", "task")),
        at(3, Mark::TurnEnd),
        at(300, Mark::Inbound),
        at(301, done("task")),
    ];
    assert_eq!(keep_from(&entries, 302 * MIN), Some(300 * MIN));
}

#[test]
fn should_return_none_when_there_are_no_entries_or_only_idle_activity() {
    use switchboard::model::bursts::keep_from;
    assert_eq!(keep_from(&[], 0), None);
    assert_eq!(keep_from(&[at(1, Mark::Activity)], 5 * MIN), None);
}

fn call(id: &str, start: i64, end: Option<i64>) -> Call {
    Call {
        id: id.into(),
        start: start * MIN,
        end: end.map(|end| end * MIN),
    }
}

#[test]
fn should_report_a_closed_call_with_its_id_when_a_foreground_bash_call_runs_thirty_seconds() {
    let entries = [
        at(0, Mark::Inbound),
        at(1, bash("a")),
        at(2, result("a")),
        at(3, Mark::TurnEnd),
    ];
    assert_eq!(
        segment(&entries, 600 * MIN).calls,
        vec![call("a", 1, Some(2))]
    );
}

#[test]
fn should_report_no_call_when_a_bash_call_is_shorter_than_thirty_seconds() {
    let entries = [
        secs(0, Mark::Inbound),
        secs(1, bash("a")),
        secs(30, result("a")),
        secs(31, Mark::TurnEnd),
    ];
    assert!(segment(&entries, 600 * MIN).calls.is_empty());
}

#[test]
fn should_report_no_call_when_the_slow_tool_is_not_bash() {
    let entries = [
        at(0, Mark::Inbound),
        at(1, read("a")),
        at(9, result("a")),
        at(10, Mark::TurnEnd),
    ];
    assert!(segment(&entries, 600 * MIN).calls.is_empty());
}

#[test]
fn should_report_each_call_separately_when_parallel_calls_overlap() {
    let entries = [
        at(0, Mark::Inbound),
        at(1, bash("a")),
        at(2, bash("b")),
        at(5, result("a")),
        at(6, result("b")),
        at(7, Mark::TurnEnd),
    ];
    let out = segment(&entries, 600 * MIN);
    assert_eq!(
        out.calls,
        vec![call("a", 1, Some(5)), call("b", 2, Some(6))]
    );
    assert_eq!(out.waits, vec![closed(1, 6)]);
}

#[test]
fn should_end_a_background_call_at_the_task_notification_when_it_started_in_the_background() {
    let entries = [
        at(0, Mark::Inbound),
        at(1, bash("a")),
        at(1, backgrounded("a", "t1")),
        at(2, Mark::TurnEnd),
        at(11, done("t1")),
    ];
    assert_eq!(
        segment(&entries, 600 * MIN).calls,
        vec![call("a", 1, Some(11))]
    );
}

#[test]
fn should_report_one_call_spanning_both_waits_when_a_call_times_out_into_the_background() {
    let entries = [
        at(0, Mark::Inbound),
        at(1, bash("a")),
        at(11, backgrounded("a", "t1")),
        at(12, Mark::TurnEnd),
        at(30, done("t1")),
        at(30, Mark::Model),
        at(31, Mark::TurnEnd),
    ];
    assert_eq!(
        segment(&entries, 600 * MIN).calls,
        vec![call("a", 1, Some(30))]
    );
}

#[test]
fn should_report_a_call_when_only_the_foreground_part_waited_and_the_task_finishes_at_once() {
    let entries = [
        at(0, Mark::Inbound),
        at(1, bash("a")),
        at(5, backgrounded("a", "t1")),
        at(5, done("t1")),
        at(6, Mark::TurnEnd),
    ];
    assert_eq!(
        segment(&entries, 600 * MIN).calls,
        vec![call("a", 1, Some(5))]
    );
}

#[test]
fn should_report_no_call_when_neither_the_foreground_nor_the_background_part_waited() {
    let entries = [
        secs(0, Mark::Inbound),
        secs(1, bash("a")),
        secs(2, backgrounded("a", "t1")),
        secs(10, done("t1")),
        secs(11, Mark::TurnEnd),
    ];
    assert!(segment(&entries, 600 * MIN).calls.is_empty());
}

#[test]
fn should_report_an_open_call_when_a_bash_call_is_still_running() {
    let entries = [at(0, Mark::Inbound), at(1, bash("a"))];
    assert_eq!(segment(&entries, 3 * MIN).calls, vec![call("a", 1, None)]);
}

#[test]
fn should_report_an_open_call_under_its_own_id_when_a_background_task_is_still_running() {
    let entries = [
        at(0, Mark::Inbound),
        at(1, bash("a")),
        at(1, backgrounded("a", "t1")),
        at(2, Mark::TurnEnd),
    ];
    assert_eq!(segment(&entries, 5 * MIN).calls, vec![call("a", 1, None)]);
}

#[test]
fn should_ignore_a_task_notification_when_no_call_started_that_task() {
    let entries = [
        at(0, Mark::Inbound),
        at(5, done("unknown")),
        at(6, Mark::TurnEnd),
    ];
    assert!(segment(&entries, 600 * MIN).calls.is_empty());
}

#[test]
fn should_release_a_burst_when_its_pending_call_is_not_bash() {
    let entries = [
        at(0, Mark::Inbound),
        at(1, read("never")),
        at(2, Mark::TurnEnd),
        at(100, Mark::Inbound),
        at(101, Mark::TurnEnd),
    ];
    assert_eq!(
        switchboard::model::bursts::keep_from(&entries, 200 * MIN),
        Some(100 * MIN)
    );
}

#[test]
fn should_release_a_burst_when_its_bash_call_never_returned_within_an_hour() {
    let entries = [
        at(0, Mark::Inbound),
        at(1, bash("lost")),
        at(100, Mark::Inbound),
        at(101, Mark::TurnEnd),
    ];
    assert_eq!(
        switchboard::model::bursts::keep_from(&entries, 200 * MIN),
        Some(100 * MIN)
    );
}

#[test]
fn should_leave_the_call_pending_when_its_result_sorts_before_its_use_at_the_same_millisecond() {
    let entries = [
        at(0, Mark::Inbound),
        at(1, result("a")),
        at(1, bash("a")),
        at(2, Mark::TurnEnd),
    ];
    let out = segment(&entries, 20 * MIN);
    assert_eq!(out.bursts, vec![open(0)]);
    assert_eq!(out.waits, vec![open(1)]);
    assert_eq!(out.calls, vec![call("a", 1, None)]);
}

#[test]
fn should_stay_in_flight_when_an_activity_line_follows_a_model_request() {
    let entries = [
        at(0, Mark::Inbound),
        at(1, Mark::Model),
        at(2, Mark::Activity),
    ];
    let out = segment(&entries, 3 * MIN);
    assert_eq!(out.bursts, vec![open(0)]);
    assert!(out.in_flight);
    assert_eq!(out.last, Some(2 * MIN));
}

#[test]
fn should_open_a_burst_when_a_task_notification_arrives_while_idle() {
    let entries = [
        at(0, Mark::Inbound),
        at(1, Mark::TurnEnd),
        at(60, done("t1")),
    ];
    assert_eq!(
        segment(&entries, 65 * MIN).bursts,
        vec![closed(0, 1), open(60)]
    );
    assert_eq!(
        segment(&entries, 600 * MIN).bursts,
        vec![closed(0, 1), closed(60, 60)]
    );
}

#[test]
fn should_report_one_open_wait_and_both_calls_when_an_open_bash_call_overlaps_an_open_background_task()
 {
    let entries = [
        at(0, Mark::Inbound),
        at(1, bash("a")),
        at(2, backgrounded("a", "t1")),
        at(3, bash("b")),
    ];
    let out = segment(&entries, 10 * MIN);
    assert_eq!(out.bursts, vec![open(0)]);
    assert_eq!(out.waits, vec![open(1)]);
    assert_eq!(out.calls, vec![call("a", 1, None), call("b", 3, None)]);
}

#[test]
fn should_time_the_call_from_the_later_use_when_a_tool_use_id_repeats() {
    let entries = [
        at(0, Mark::Inbound),
        at(1, bash("a")),
        at(5, bash("a")),
        at(6, result("a")),
        at(7, Mark::TurnEnd),
    ];
    let out = segment(&entries, 600 * MIN);
    assert_eq!(out.bursts, vec![closed(0, 7)]);
    assert_eq!(out.waits, vec![closed(5, 6)]);
    assert_eq!(out.calls, vec![call("a", 5, Some(6))]);
}

#[test]
fn should_keep_the_burst_open_when_a_non_bash_call_is_pending_past_the_quiet_cutoff() {
    let entries = [
        at(0, Mark::Inbound),
        at(1, read("a")),
        at(25, result("a")),
        at(26, Mark::TurnEnd),
    ];
    let out = segment(&entries, 60 * MIN);
    assert_eq!(out.bursts, vec![closed(0, 26)]);
    assert!(out.waits.is_empty());
}
