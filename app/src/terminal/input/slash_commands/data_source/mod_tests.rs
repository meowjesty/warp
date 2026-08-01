use super::{
    dynamic_command_selection_text, parse_dynamic_command, prefix_match_bonus, slash_command_match,
    static_command_is_shadowed,
};
use crate::ai::agent::conversation::AIConversationId;
use crate::search::slash_command_menu::fuzzy_match::SlashCommandFuzzyMatchResult;
use crate::search::slash_command_menu::static_commands::commands;
use crate::terminal::input::slash_command_model::DynamicSlashCommand;

fn dynamic_command(
    conversation_id: AIConversationId,
    name: &str,
    input_hint: Option<&str>,
) -> DynamicSlashCommand {
    DynamicSlashCommand {
        conversation_id,
        name: name.to_owned(),
        description: format!("Run {name}"),
        input_hint: input_hint.map(str::to_owned),
    }
}

#[test]
fn exact_match_returns_full_bonus() {
    // Query "new" exactly matches the name "/new" (after stripping '/').
    let bonus = prefix_match_bonus("new", "/new");
    assert!((bonus - 100.0).abs() < f64::EPSILON);
}

#[test]
fn partial_prefix_returns_proportional_bonus() {
    // "for" is a prefix of "fork" → coverage 3/4 = 75.
    let bonus = prefix_match_bonus("for", "/fork");
    assert!((bonus - 75.0).abs() < f64::EPSILON);
}

#[test]
fn non_prefix_returns_zero() {
    // "new" is NOT a prefix of "create-new-project".
    let bonus = prefix_match_bonus("new", "/create-new-project");
    assert!((bonus - 0.0).abs() < f64::EPSILON);
}

#[test]
fn case_insensitive() {
    let bonus = prefix_match_bonus("new", "/New");
    assert!((bonus - 100.0).abs() < f64::EPSILON);
}

#[test]
fn name_without_slash_prefix() {
    // Skills don't have the '/' prefix in their name.
    let bonus = prefix_match_bonus("figma", "figma-create-new-file");
    let coverage = 5.0 / 21.0 * 100.0;
    assert!((bonus - coverage).abs() < f64::EPSILON);
}

#[test]
fn short_prefix_match_ranks_above_longer_fuzzy_match() {
    // Simulates the reported issue: query "new" should give /new a much
    // higher combined score than /figma-create-new-file.
    let short_match = SlashCommandFuzzyMatchResult::try_match("new", "/new", None).unwrap();
    let long_match =
        SlashCommandFuzzyMatchResult::try_match("new", "/figma-create-new-file", None).unwrap();

    const SCORE_MULTIPLIER: f64 = 1000.0;

    let short_score = short_match.score() * SCORE_MULTIPLIER
        + prefix_match_bonus("new", "/new") * SCORE_MULTIPLIER
        + 1.0 / "/new".len() as f64;
    let long_score = long_match.score() * SCORE_MULTIPLIER
        + prefix_match_bonus("new", "/figma-create-new-file") * SCORE_MULTIPLIER
        + 1.0 / "/figma-create-new-file".len() as f64;

    assert!(
        short_score > long_score,
        "/new score ({short_score}) should be greater than /figma-create-new-file score ({long_score})"
    );
}

#[test]
fn dynamic_commands_use_shared_fuzzy_and_prefix_policy() {
    let (_, exact_score) = slash_command_match("$skill-name", "/$skill-name")
        .expect("punctuated exact dynamic command should match");
    let (_, fuzzy_score) = slash_command_match("skill", "/$skill-name")
        .expect("dynamic command should use existing fuzzy matching");

    assert!(exact_score > fuzzy_score);
    assert!(slash_command_match("unrelated-query", "/$skill-name").is_none());
}

#[test]
fn dynamic_command_token_preserves_punctuation_exactly() {
    let conversation_id = AIConversationId::new();
    let command = dynamic_command(conversation_id, "$skill-name", Some("<prompt>"));
    let detected = parse_dynamic_command(&[command], "/$skill-name explain this")
        .expect("punctuated command should parse");

    assert_eq!(detected.command.name, "$skill-name");
    assert_eq!(detected.argument.as_deref(), Some("explain this"));
}

#[test]
fn dynamic_command_shadows_static_command_with_same_token() {
    let command = dynamic_command(AIConversationId::new(), "plan", None);

    assert!(static_command_is_shadowed(&commands::PLAN, &[command]));
}

#[test]
fn stale_dynamic_selection_does_nothing() {
    let active_conversation_id = AIConversationId::new();
    let stale_conversation_id = AIConversationId::new();
    let current = dynamic_command(active_conversation_id, "compact", None);
    let changed_snapshot = DynamicSlashCommand {
        description: "Updated description".to_owned(),
        ..current.clone()
    };

    assert_eq!(
        dynamic_command_selection_text(&current, Some(active_conversation_id), &[changed_snapshot]),
        None
    );
    assert_eq!(
        dynamic_command_selection_text(&current, Some(stale_conversation_id), &[current.clone()]),
        None
    );
    assert_eq!(
        dynamic_command_selection_text(&current, Some(active_conversation_id), &[current.clone()],),
        Some("/compact".to_owned())
    );
}

#[test]
fn dynamic_selection_with_input_hint_inserts_owned_argument_prefix() {
    let conversation_id = AIConversationId::new();
    let command = dynamic_command(conversation_id, "$skill-name", Some("owned adapter hint"));

    assert_eq!(
        dynamic_command_selection_text(&command, Some(conversation_id), &[command.clone()]),
        Some("/$skill-name ".to_owned())
    );
    assert_eq!(command.input_hint.as_deref(), Some("owned adapter hint"));
}
