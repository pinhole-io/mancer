use super::*;

pub(super) fn run_settings_command(client: &Client, session: &SessionId, command: Command) -> Note {
    match command {
        Command::ConfigGet => match client.config_get(&session) {
            Ok(section) => Note::Agents(section),
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::ConfigSet(agents) => match client.config_set(&session, &agents) {
            Ok(section) => Note::Agents(section),
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::FeaturesGet => match client.features_get(&session) {
            Ok(flags) => Note::Features(flags),
            Err(error) => Note::FeaturesFailed(error.to_string()),
        },
        Command::FeaturesSet(flags) => match client.features_set(&session, flags) {
            Ok(flags) => Note::Features(flags),
            Err(error) => Note::FeaturesFailed(error.to_string()),
        },
        Command::PermissionsGet => match client.permissions_get(&session) {
            Ok(mode) => Note::AskMode(mode),
            Err(error) => Note::AskModeFailed(error.to_string()),
        },
        Command::PermissionsSet(mode) => match client.permissions_set(&session, mode) {
            Ok(mode) => Note::AskMode(mode),
            Err(error) => Note::AskModeFailed(error.to_string()),
        },
        Command::RulesList => match client.rules_list(&session) {
            Ok(rules) => Note::Rules(rules),
            Err(error) => Note::RulesFailed(error.to_string()),
        },
        Command::RulesPut { rule, previous_id } => {
            match client.rules_put(&session, &rule, previous_id.as_deref()) {
                Ok(rules) => Note::Rules(rules),
                Err(error) => Note::RulesFailed(error.to_string()),
            }
        }
        Command::RulesDelete(id) => match client.rules_delete(&session, &id) {
            Ok(rules) => Note::Rules(rules),
            Err(error) => Note::RulesFailed(error.to_string()),
        },
        Command::SetupSave(key) => match client.setup_save_key(&session, &key) {
            Ok(status) => Note::SetupStatus {
                key_present: status.key_present,
            },
            Err(error) => Note::SetupFailed(error.to_string()),
        },
        // `run_command` routes only the commands above to this helper.
        _ => Note::CallFailed("unsupported command".to_string()),
    }
}
