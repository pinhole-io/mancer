use super::client::unknown_method;
use super::*;

pub(super) fn decode_settings_frame(id: u64, method: &str, params: &Value) -> ClientFrame {
    match method {
        METHOD_CONFIG_GET => match config_get_params(params) {
            Ok((session_id, section)) => ClientFrame::ConfigGet {
                id,
                session_id,
                section,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_CONFIG_SET => match config_set_params(params) {
            Ok((session_id, section, agents)) => ClientFrame::ConfigSet {
                id,
                session_id,
                section,
                agents,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_FEATURES_GET => match session_params(params) {
            Ok(session_id) => ClientFrame::FeaturesGet { id, session_id },
            Err(message) => reject_params(id, message),
        },
        METHOD_FEATURES_SET => match features_params(params) {
            Ok((session_id, flags)) => ClientFrame::FeaturesSet {
                id,
                session_id,
                flags,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_PERMISSIONS_GET => match session_params(params) {
            Ok(session_id) => ClientFrame::PermissionsGet { id, session_id },
            Err(message) => reject_params(id, message),
        },
        METHOD_PERMISSIONS_SET => match permissions_params(params) {
            Ok((session_id, mode)) => ClientFrame::PermissionsSet {
                id,
                session_id,
                mode,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_RULES_LIST => match session_params(params) {
            Ok(session_id) => ClientFrame::RulesList { id, session_id },
            Err(message) => reject_params(id, message),
        },
        METHOD_RULES_PUT => match rules_put_params(params) {
            Ok(RulesPutParams {
                session_id,
                rule_id,
                previous_id,
                mode,
                description,
                paths,
                body,
            }) => ClientFrame::RulesPut {
                id,
                session_id,
                rule_id,
                previous_id,
                mode,
                description,
                paths,
                body,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_RULES_DELETE => match rules_delete_params(params) {
            Ok((session_id, rule_id)) => ClientFrame::RulesDelete {
                id,
                session_id,
                rule_id,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_SETUP_STATUS => match session_params(params) {
            Ok(session_id) => ClientFrame::SetupStatus { id, session_id },
            Err(message) => reject_params(id, message),
        },
        METHOD_SETUP_SAVE_KEY => match setup_key_params(params) {
            Ok((session_id, key)) => ClientFrame::SetupSaveKey {
                id,
                session_id,
                key,
            },
            Err(message) => reject_params(id, message),
        },
        _ => unknown_method(id),
    }
}
