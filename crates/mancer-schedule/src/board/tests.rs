use super::*;
use crate::when::parse;

fn schedule(name: &str, catch_up: CatchUp, overlap: Overlap) -> Result<Spec, ScheduleError> {
    schedule_spec(
        name.to_string(),
        parse("every 60s")?,
        Policy {
            catch_up,
            overlap,
            rate_secs: 60,
        },
        Origin {
            owner: Owner::User,
            created_by: String::new(),
            session: String::new(),
            reason: String::new(),
        },
    )
}

#[test]
fn the_first_sight_anchors_and_a_later_tick_fires_once() -> Result<(), ScheduleError> {
    let mut board = Board::default();
    board.reconcile(vec![schedule("triage", CatchUp::Once, Overlap::Skip)?], &[]);
    assert!(board.tick(1_000).is_empty());
    assert!(board.tick(1_030).is_empty());
    assert_eq!(board.tick(1_070), vec!["triage".to_string()]);
    board.begin("triage", 1_070, false)?;
    assert!(board.begin("triage", 1_070, true).is_err());
    let stopped = board.finish_run(Finish {
        name: "triage",
        result: "session agent=bot:qa",
        message: "hello",
        agent: "bot:qa",
        project: "/work/acme",
        worktree: true,
        done: false,
        now: 1_070,
    });
    assert!(!stopped.again);
    assert_eq!(board.rows(1_070)[0].last_result, "session agent=bot:qa");
    assert_eq!(board.runs()[0].message, "hello");
    assert_eq!(board.runs()[0].name, "triage");
    assert_eq!(board.runs()[0].agent, "bot:qa");
    assert_eq!(board.runs()[0].project, "/work/acme");
    assert!(board.runs()[0].worktree);
    assert!(!board.runs()[0].done);
    let Some(id) = stopped.run else {
        return Err(ScheduleError::message("missing run id"));
    };
    assert!(board.answer(id, "world"));
    assert_eq!(board.runs()[0].response, "world");
    assert!(board.runs()[0].done);
    Ok(())
}

#[test]
fn runs_keep_agent_and_project_across_restarts() -> Result<(), ScheduleError> {
    let mut board = Board::default();
    board.reconcile(vec![schedule("watch", CatchUp::Once, Overlap::Skip)?], &[]);
    board.begin("watch", 1_000, true)?;
    let stopped = board.finish("watch", "session agent=mine", "check", false, 1_000);
    let Some(id) = stopped.run else {
        return Err(ScheduleError::message("missing run id"));
    };
    board.set_target(id, "bot:researcher", "/home/user/acme");
    board.set_worktree(id, true);

    let restored = board.runs().to_vec();
    let mut restarted = Board::default();
    restarted.set_runs(restored);
    assert_eq!(restarted.runs().len(), 1);
    assert_eq!(restarted.runs()[0].id, id);
    assert_eq!(restarted.runs()[0].agent, "bot:researcher");
    assert_eq!(restarted.runs()[0].project, "/home/user/acme");
    assert!(restarted.runs()[0].worktree);
    assert!(!restarted.runs()[0].done);
    Ok(())
}

#[test]
fn pause_blocks_the_tick_and_a_forced_run_still_starts() -> Result<(), ScheduleError> {
    let mut board = Board::default();
    board.reconcile(
        vec![schedule("triage", CatchUp::Once, Overlap::Queue)?],
        &[],
    );
    board.tick(1_000);
    board.pause("triage")?;
    assert!(board.tick(1_200).is_empty());
    board.begin("triage", 1_200, true)?;
    let event = event_spec(
        "on-crash".to_string(),
        "service.crashed".to_string(),
        Policy {
            catch_up: CatchUp::Skip,
            overlap: Overlap::Skip,
            rate_secs: 60,
        },
        Origin {
            owner: Owner::Agent,
            created_by: "harn".to_string(),
            session: "thread-1".to_string(),
            reason: "watch crashes".to_string(),
        },
    )?;
    board.reconcile(
        vec![schedule("triage", CatchUp::Once, Overlap::Queue)?, event],
        &board.saved(),
    );
    assert!(
        board
            .triggers("service.crashed", 2_000, gate::CHAIN_CAP)
            .is_empty()
    );
    assert_eq!(board.rows(2_000)[1].last_result.as_str(), "chain cap");
    assert!(board.rows(2_000)[0].paused);
    Ok(())
}

#[test]
fn hold_fresh_pauses_only_a_new_job_from_a_reviewed_creator() -> Result<(), ScheduleError> {
    let mut board = Board::default();
    let kept = schedule_spec(
        "kept".to_string(),
        parse("every 60s")?,
        Policy {
            catch_up: CatchUp::Once,
            overlap: Overlap::Skip,
            rate_secs: 60,
        },
        Origin {
            owner: Owner::Agent,
            created_by: "harn".to_string(),
            session: String::new(),
            reason: String::new(),
        },
    )?;
    let fresh = schedule_spec(
        "fresh".to_string(),
        parse("every 60s")?,
        Policy {
            catch_up: CatchUp::Once,
            overlap: Overlap::Skip,
            rate_secs: 60,
        },
        Origin {
            owner: Owner::Agent,
            created_by: "harn".to_string(),
            session: String::new(),
            reason: String::new(),
        },
    )?;
    let other = schedule("user", CatchUp::Once, Overlap::Skip)?;
    board.reconcile(vec![kept, fresh, other], &[]);
    board.hold_fresh(&["harn".to_string()], &["kept".to_string()]);
    let rows = board.rows(0);
    let paused = |name: &str| {
        rows.iter()
            .find(|row| row.name == name)
            .is_some_and(|row| row.paused)
    };
    assert!(!paused("kept"));
    assert!(paused("fresh"));
    assert!(!paused("user"));
    Ok(())
}
