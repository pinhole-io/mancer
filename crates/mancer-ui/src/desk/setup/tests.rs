use super::{SetupStep, should_show};

#[test]
fn setup_stays_closed_after_it_is_done() {
    assert!(!should_show(true, false));
    assert!(should_show(false, false));
    assert!(!should_show(false, true));
}

#[test]
fn setup_steps_walk_through_voice_before_done() {
    let mut forward = vec![SetupStep::Welcome];
    while let Some(&last) = forward.last() {
        let next = last.next();
        if next == last {
            break;
        }
        forward.push(next);
    }
    assert_eq!(
        forward,
        vec![
            SetupStep::Welcome,
            SetupStep::Key,
            SetupStep::Appearance,
            SetupStep::Agents,
            SetupStep::Features,
            SetupStep::Voice,
            SetupStep::Done,
        ]
    );
    assert_eq!(forward.len(), usize::from(SetupStep::TOTAL));
    for (idx, step) in forward.iter().enumerate() {
        assert_eq!(usize::from(step.index()), idx + 1);
    }

    let mut backward = vec![SetupStep::Done];
    while let Some(&last) = backward.last() {
        let prev = last.prev();
        if prev == last {
            break;
        }
        backward.push(prev);
    }
    backward.reverse();
    assert_eq!(backward, forward);
}
