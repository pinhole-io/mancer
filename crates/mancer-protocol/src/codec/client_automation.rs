use super::client::unknown_method;
use super::*;

pub(super) fn decode_automation_frame(id: u64, method: &str, params: &Value) -> ClientFrame {
    match method {
        METHOD_SERVICE_LIST => match session_params(params) {
            Ok(session_id) => ClientFrame::ServiceList { id, session_id },
            Err(message) => reject_params(id, message),
        },
        METHOD_SERVICE_LOGS => match service_id_params(params) {
            Ok((session_id, service_id)) => ClientFrame::ServiceLogs {
                id,
                session_id,
                service_id,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_SERVICE_START => match service_start_params(params) {
            Ok((session_id, name, project, run)) => ClientFrame::ServiceStart {
                id,
                session_id,
                name,
                project,
                run,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_SERVICE_STOP => match service_id_params(params) {
            Ok((session_id, service_id)) => ClientFrame::ServiceStop {
                id,
                session_id,
                service_id,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_SERVICE_RESTART => match service_id_params(params) {
            Ok((session_id, service_id)) => ClientFrame::ServiceRestart {
                id,
                session_id,
                service_id,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_SERVICE_PERSIST => match service_id_params(params) {
            Ok((session_id, service_id)) => ClientFrame::ServicePersist {
                id,
                session_id,
                service_id,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_SERVICE_SET => match service_set_params(params) {
            Ok((session_id, service_id, restart)) => ClientFrame::ServiceSet {
                id,
                session_id,
                service_id,
                restart,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_REVIEW_LIST => match folder_params(params) {
            Ok((session_id, folder)) => ClientFrame::ReviewList {
                id,
                session_id,
                folder,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_REVIEW_DIFF => match review_id_params(params) {
            Ok((session_id, folder, review_id)) => ClientFrame::ReviewDiff {
                id,
                session_id,
                folder,
                review_id,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_REVIEW_ACCEPT => match review_id_params(params) {
            Ok((session_id, folder, review_id)) => ClientFrame::ReviewAccept {
                id,
                session_id,
                folder,
                review_id,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_REVIEW_TOSS => match review_id_params(params) {
            Ok((session_id, folder, review_id)) => ClientFrame::ReviewToss {
                id,
                session_id,
                folder,
                review_id,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_JOB_LIST => match session_params(params) {
            Ok(session_id) => ClientFrame::JobList { id, session_id },
            Err(message) => reject_params(id, message),
        },
        METHOD_JOB_RUN => match job_id_params(params) {
            Ok((session_id, job_id)) => ClientFrame::JobRun {
                id,
                session_id,
                job_id,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_JOB_PAUSE => match job_id_params(params) {
            Ok((session_id, job_id)) => ClientFrame::JobPause {
                id,
                session_id,
                job_id,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_JOB_RESUME => match job_id_params(params) {
            Ok((session_id, job_id)) => ClientFrame::JobResume {
                id,
                session_id,
                job_id,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_JOB_SAVE => match job_save_params(params) {
            Ok((session_id, draft)) => ClientFrame::JobSave {
                id,
                session_id,
                draft,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_JOB_REMOVE => match job_id_params(params) {
            Ok((session_id, job_id)) => ClientFrame::JobRemove {
                id,
                session_id,
                job_id,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_BOT_LIST => match session_params(params) {
            Ok(session_id) => ClientFrame::BotList { id, session_id },
            Err(message) => reject_params(id, message),
        },
        METHOD_BOT_SAVE => match bot_save_params(params) {
            Ok((session_id, bot)) => ClientFrame::BotSave {
                id,
                session_id,
                bot,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_BOT_DELETE => match bot_id_params(params) {
            Ok((session_id, bot_id)) => ClientFrame::BotDelete {
                id,
                session_id,
                bot_id,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_BOT_WAKE => match bot_wake_params(params) {
            Ok((session_id, bot_id, prompt)) => ClientFrame::BotWake {
                id,
                session_id,
                bot_id,
                prompt,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_BOT_PAUSE => match bot_id_params(params) {
            Ok((session_id, bot_id)) => ClientFrame::BotPause {
                id,
                session_id,
                bot_id,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_BOT_LIVE_VIEW => match bot_live_view_params(params) {
            Ok((session_id, bot_id, interactive)) => ClientFrame::BotLiveView {
                id,
                session_id,
                bot_id,
                interactive,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_BOT_RELEASE_TAKEOVER => match bot_id_params(params) {
            Ok((session_id, bot_id)) => ClientFrame::BotReleaseTakeover {
                id,
                session_id,
                bot_id,
            },
            Err(message) => reject_params(id, message),
        },
        _ => unknown_method(id),
    }
}
