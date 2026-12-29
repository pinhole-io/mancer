use super::{
    HARN_SUBMIT_BYTES, append_assistant_text, fit_harn_prompt, memory_preamble, placed_changes,
};
use mancer_protocol::FileChange;
use std::path::Path;

fn change(path: &str) -> FileChange {
    FileChange {
        path: path.to_string(),
        diff: "-old\n+new\n".to_string(),
    }
}

#[test]
fn a_path_inside_the_folder_stays_relative() {
    let folder = Path::new("/work/app");
    let placed = placed_changes(
        folder,
        &[
            change("/work/app/src/main.rs"),
            change("src/lib.rs"),
            change("/work/app/../secret.rs"),
            change("../secret.rs"),
            change("/other/file.rs"),
            change("/work/app"),
        ],
    );
    let paths: Vec<&str> = placed.iter().map(|item| item.path.as_str()).collect();
    assert_eq!(paths, ["src/main.rs", "src/lib.rs"]);
}

#[test]
fn assistant_replies_split_after_a_tool_and_join_stream_chunks() {
    let mut stored = String::new();
    let mut after_tool = false;
    append_assistant_text(&mut stored, "I started ", &mut after_tool);
    append_assistant_text(&mut stored, "the wave.", &mut after_tool);
    assert_eq!(stored, "I started the wave.");
    after_tool = true;
    append_assistant_text(&mut stored, "The site is ready.", &mut after_tool);
    assert_eq!(stored, "I started the wave.\n\nThe site is ready.");
}

#[test]
fn an_injected_prompt_fits_the_harn_submit_limit() -> Result<(), String> {
    let memory = memory_preamble(&"é".repeat(20_000));
    let prompt = format!("{memory}\n\nstart django as a service");
    assert!(prompt.len() > HARN_SUBMIT_BYTES);
    let fitted = fit_harn_prompt(&prompt).map_err(str::to_string)?;
    assert!(fitted.len() <= HARN_SUBMIT_BYTES, "{}", fitted.len());
    assert_eq!(
        mancer_protocol::visible_user_text(&fitted),
        "start django as a service"
    );
    assert!(fitted.starts_with(mancer_acp::MEMORY_OPEN));
    assert!(fitted.contains(mancer_acp::MEMORY_CLOSE));
    assert!(fitted.contains("This block is a retrieved reference."));
    Ok(())
}

#[test]
fn a_short_prompt_is_unchanged_by_the_harn_limit() -> Result<(), String> {
    let prompt = format!("{}\n\ntry again", memory_preamble("Nick"));
    let fitted = fit_harn_prompt(&prompt).map_err(str::to_string)?;
    assert_eq!(fitted, prompt);
    Ok(())
}

#[test]
fn a_request_larger_than_the_harn_limit_is_rejected() -> Result<(), String> {
    let prompt = "a".repeat(HARN_SUBMIT_BYTES + 1);
    let error = match fit_harn_prompt(&prompt) {
        Ok(_) => return Err("oversized request was accepted".to_string()),
        Err(error) => error,
    };
    assert_eq!(error, "the request is too large for the agent");
    Ok(())
}

#[test]
fn a_system_fallback_stays_in_front_of_a_clipped_prompt() -> Result<(), String> {
    let memory = memory_preamble(&"m".repeat(20_000));
    let typed = format!("{memory}\n\ntry again");
    let prompt = mancer_acp::wrap_system("Desk rule.", &typed);
    let fitted = fit_harn_prompt(&prompt).map_err(str::to_string)?;
    assert!(fitted.len() <= HARN_SUBMIT_BYTES);
    assert!(fitted.starts_with(mancer_acp::SYSTEM_OPEN));
    assert!(fitted.contains("Desk rule."));
    assert_eq!(mancer_protocol::visible_user_text(&fitted), "try again");
    Ok(())
}
