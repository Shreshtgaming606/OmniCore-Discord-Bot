//! Explicit, per-member server memories. Raw conversation turns stay channel-scoped.
use crate::{CustomContext, Error, database, retention};
use futures::TryStreamExt;
use mongodb::{
    IndexModel,
    bson::{DateTime, Document, doc},
    options::IndexOptions,
};
use once_cell::sync::Lazy;
use poise::CreateReply;
use poise::serenity_prelude as serenity;

pub const COLLECTION: &str = "ai_memories";
const MAX_FACTS: usize = 8;
const MAX_CHARS: usize = 250;
static ADD_LOCK: Lazy<tokio::sync::Mutex<()>> = Lazy::new(|| tokio::sync::Mutex::new(()));

pub(crate) async fn ensure_indexes() -> mongodb::error::Result<()> {
    let col = database::get_collection(COLLECTION)?;
    col.create_index(
        IndexModel::builder()
            .keys(doc! { "expiresAt": 1 })
            .options(
                IndexOptions::builder()
                    .name("ai_memories_ttl".to_string())
                    .expire_after(std::time::Duration::ZERO)
                    .build(),
            )
            .build(),
    )
    .await?;
    col.create_index(
        IndexModel::builder()
            .keys(doc! { "guild_id": 1, "user_id": 1, "createdAt": 1 })
            .options(
                IndexOptions::builder()
                    .name("ai_memories_owner".to_string())
                    .build(),
            )
            .build(),
    )
    .await?;
    Ok(())
}

fn scope(guild: u64, user: u64) -> Document {
    doc! { "guild_id": guild.to_string(), "user_id": user.to_string(), "expiresAt": { "$gt": DateTime::now() } }
}

async fn facts(guild: u64, user: u64) -> mongodb::error::Result<Vec<Document>> {
    database::get_collection(COLLECTION)?
        .find(scope(guild, user))
        .sort(doc! { "createdAt": 1, "_id": 1 })
        .limit(MAX_FACTS as i64 + 1)
        .await?
        .try_collect()
        .await
}

pub(crate) async fn context(guild: u64, user: u64) -> mongodb::error::Result<Vec<String>> {
    Ok(facts(guild, user)
        .await?
        .into_iter()
        .filter_map(|doc| doc.get_str("text").ok().map(str::to_owned))
        .take(MAX_FACTS)
        .collect())
}

fn validate(input: &str) -> Result<&str, &'static str> {
    let value = input.trim();
    if value.is_empty() || value.chars().count() > MAX_CHARS || value.contains(['\n', '\r']) {
        return Err("Write one memory in 1–250 characters.");
    }
    let lower = value.to_ascii_lowercase();
    if [
        "password",
        "api key",
        "secret key",
        "access token",
        "credit card",
        "social security number",
    ]
    .iter()
    .any(|term| lower.contains(term))
    {
        return Err(
            "Please do not save passwords, keys, payment details, or other secrets as AI memories.",
        );
    }
    Ok(value)
}

#[derive(Debug, PartialEq, Eq)]
enum AddResult {
    Saved,
    Exists,
    Full,
}

async fn add_fact(guild: u64, user: u64, text: &str) -> Result<AddResult, Error> {
    let text = validate(text).map_err(|message| message.to_string())?;
    let _guard = ADD_LOCK.lock().await;
    let current = facts(guild, user).await?;
    if current.iter().any(|doc| {
        doc.get_str("text")
            .is_ok_and(|saved| saved.eq_ignore_ascii_case(text))
    }) {
        return Ok(AddResult::Exists);
    }
    if current.len() >= MAX_FACTS {
        return Ok(AddResult::Full);
    }
    let now = DateTime::now();
    database::get_collection(COLLECTION)?
        .insert_one(doc! {
            "guild_id": guild.to_string(), "user_id": user.to_string(), "text": text,
            "createdAt": now, "expiresAt": retention::expires_at(now)
        })
        .await?;
    Ok(AddResult::Saved)
}

fn remember_request(content: &str, bot_id: u64, direct_reply: bool) -> Option<&str> {
    let plain = format!("<@{bot_id}>");
    let nick = format!("<@!{bot_id}>");
    let after = content
        .split_once(&plain)
        .map(|(_, after)| after)
        .or_else(|| content.split_once(&nick).map(|(_, after)| after))
        .or_else(|| direct_reply.then_some(content))?
        .trim_start_matches(|ch: char| ch.is_whitespace() || ch == ',' || ch == ':');
    let lower = after.to_ascii_lowercase();
    let prefix = if lower.starts_with("remember that ") {
        "remember that "
    } else if lower.starts_with("remember ") {
        "remember "
    } else {
        return None;
    };
    Some(after[prefix.len()..].trim())
}

pub(crate) async fn maybe_remember(
    ctx: &serenity::Context,
    msg: &serenity::Message,
    bot_id: u64,
    guild: u64,
) -> Result<bool, Error> {
    let direct_reply = msg
        .message_reference
        .as_ref()
        .zip(msg.referenced_message.as_ref())
        .is_some_and(|(reference, original)| {
            reference.kind == serenity::MessageReferenceKind::Default
                && reference.channel_id == msg.channel_id
                && reference.guild_id.is_none_or(|id| Some(id) == msg.guild_id)
                && reference.message_id == Some(original.id)
                && original.channel_id == msg.channel_id
                && original.guild_id == msg.guild_id
                && original.author.id.get() == bot_id
        });
    let Some(fact) = remember_request(&msg.content, bot_id, direct_reply) else {
        return Ok(false);
    };
    let response = match validate(fact) {
        Err(message) => message.to_string(),
        Ok(_) => match add_fact(guild, msg.author.id.get(), fact).await? {
            AddResult::Saved => "I'll remember that for this server for 30 days. I may mention it in public replies to you, so do not save private details. Use /memory list, /memory forget, or /memory clear to manage it.".to_string(),
            AddResult::Exists => "I already have that saved for you in this server.".to_string(),
            AddResult::Full => "You have eight saved memories in this server. Use /memory forget before adding another.".to_string(),
        },
    };
    msg.reply(&ctx.http, response).await?;
    Ok(true)
}

async fn permitted(ctx: &CustomContext<'_>) -> Result<Option<u64>, Error> {
    let guild = ctx
        .guild_id()
        .ok_or("This command requires a server")?
        .get();
    if !database::is_ai_approved(guild).await? {
        ctx.send(CreateReply::default().content("Personal memories are available when OmniCore's local AI is approved for this server.").ephemeral(true)).await?;
        return Ok(None);
    }
    Ok(Some(guild))
}

async fn reply(ctx: &CustomContext<'_>, text: impl Into<String>) -> Result<(), Error> {
    ctx.send(CreateReply::default().content(text.into()).ephemeral(true))
        .await?;
    Ok(())
}

#[poise::command(
    slash_command,
    guild_only,
    subcommands("add", "list", "forget", "clear"),
    subcommand_required,
    category = "AI"
)]
pub(crate) async fn memory(_ctx: CustomContext<'_>) -> Result<(), Error> {
    Ok(())
}

#[poise::command(slash_command, guild_only, category = "AI")]
async fn add(
    ctx: CustomContext<'_>,
    #[description = "A fact or preference OmniCore may use across this server"] fact: String,
) -> Result<(), Error> {
    let Some(guild) = permitted(&ctx).await? else {
        return Ok(());
    };
    match validate(&fact) {
        Err(message) => reply(&ctx, message).await,
        Ok(_) => match add_fact(guild, ctx.author().id.get(), &fact).await? {
            AddResult::Saved => reply(&ctx, "Saved for this server for 30 days. OmniCore may mention it in public replies to you, so do not save private details. Use /memory list or /memory clear to manage it.").await,
            AddResult::Exists => reply(&ctx, "I already have that memory saved for you in this server.").await,
            AddResult::Full => reply(&ctx, "You have eight saved memories in this server. Use /memory forget before adding another.").await,
        }
    }
}

#[poise::command(slash_command, guild_only, category = "AI")]
async fn list(ctx: CustomContext<'_>) -> Result<(), Error> {
    let guild = ctx
        .guild_id()
        .ok_or("This command requires a server")?
        .get();
    let facts = context(guild, ctx.author().id.get()).await?;
    if facts.is_empty() {
        return reply(&ctx, "You have no saved memories in this server. Use /memory add to save a preference or fact.").await;
    }
    let lines = facts
        .iter()
        .enumerate()
        .map(|(i, fact)| format!("{}. {}", i + 1, fact.replace(['@', '`'], "")))
        .collect::<Vec<_>>()
        .join("\n");
    reply(&ctx, format!("Your saved memories in this server (expire 30 days after saving):\n{lines}\nUse /memory forget with a number, or /memory clear.")).await
}

#[poise::command(slash_command, guild_only, category = "AI")]
async fn forget(
    ctx: CustomContext<'_>,
    #[description = "Number shown by /memory list"] number: i32,
) -> Result<(), Error> {
    let guild = ctx
        .guild_id()
        .ok_or("This command requires a server")?
        .get();
    let current = facts(guild, ctx.author().id.get()).await?;
    if number < 1 || number as usize > current.len() {
        return reply(&ctx, "Choose a number shown by /memory list.").await;
    }
    let id = current[number as usize - 1].get_object_id("_id")?;
    database::get_collection(COLLECTION)?.delete_one(doc! { "_id": id, "guild_id": guild.to_string(), "user_id": ctx.author().id.to_string() }).await?;
    reply(&ctx, "That memory was deleted.").await
}

#[poise::command(slash_command, guild_only, category = "AI")]
async fn clear(ctx: CustomContext<'_>) -> Result<(), Error> {
    let guild = ctx
        .guild_id()
        .ok_or("This command requires a server")?
        .get();
    database::get_collection(COLLECTION)?
        .delete_many(doc! { "guild_id": guild.to_string(), "user_id": ctx.author().id.to_string() })
        .await?;
    reply(&ctx, "Your saved memories in this server were deleted. Recent conversation turns still expire after 30 days; use /delete_my_data to remove your stored AI data.").await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn memory_is_bounded_and_refuses_obvious_secrets() {
        assert_eq!(
            validate("I prefer short answers"),
            Ok("I prefer short answers")
        );
        assert!(validate(&"x".repeat(251)).is_err());
        assert!(validate("my password is abc").is_err());
        assert!(validate("one\ntwo").is_err());
    }
    #[test]
    fn scope_is_member_and_guild_specific_and_unexpired() {
        let filter = scope(12, 34);
        assert_eq!(filter.get_str("guild_id").unwrap(), "12");
        assert_eq!(filter.get_str("user_id").unwrap(), "34");
        assert!(filter.get_document("expiresAt").is_ok());
    }

    #[test]
    fn natural_memory_only_uses_direct_bot_request() {
        assert_eq!(
            remember_request("<@42> remember that I prefer short replies", 42, false),
            Some("I prefer short replies")
        );
        assert_eq!(
            remember_request("<@!42>: remember I like tea", 42, false),
            Some("I like tea")
        );
        assert!(remember_request("remember that I like tea", 42, false).is_none());
        assert_eq!(
            remember_request("remember that I like tea", 42, true),
            Some("I like tea")
        );
        assert!(remember_request("<@42> why did they say remember that?", 42, false).is_none());
    }
}
