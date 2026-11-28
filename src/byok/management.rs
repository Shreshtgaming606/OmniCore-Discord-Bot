use super::storage::{Limits, UsageSummary};
use crate::automod::config::{AutoModConfig, Sensitivity};
use serde::Deserialize;
use std::collections::HashMap;
use std::time::Duration;

#[derive(Clone, Debug)]
pub(super) struct Choice {
    pub id: u64,
    pub name: String,
    pub private_log: bool,
}

#[derive(Clone, Debug, Default)]
pub(super) struct GuildChoices {
    pub channels: Vec<Choice>,
    pub roles: Vec<Choice>,
}

pub(super) struct ExtraSettings {
    pub thinking: bool,
    pub prompt: PromptChange,
}

pub(super) enum PromptChange {
    Keep,
    Replace(String),
    Clear,
}

fn esc(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn checked(value: bool) -> &'static str {
    if value { "checked" } else { "" }
}

fn option(value: &str, current: &str) -> String {
    format!(
        "<option value=\"{value}\" {}>{value}</option>",
        if value == current { "selected" } else { "" }
    )
}

#[derive(Deserialize)]
pub(super) struct ManagementForm {
    pub csrf: String,
    automod_enabled: Option<String>,
    warnings_enabled: Option<String>,
    timeouts_enabled: Option<String>,
    notify_owner: Option<String>,
    notify_developers: Option<String>,
    log_channel: String,
    sensitivity: String,
    moderate_minutes: String,
    serious_minutes: String,
    severe_minutes: String,
    extreme_minutes: String,
    user_daily: String,
    guild_daily: String,
    output_tokens: String,
    concurrency: String,
    vision_enabled: Option<String>,
    max_images: String,
    dm_vision_enabled: Option<String>,
    ai_thinking: Option<String>,
    prompt_action: String,
    ai_prompt: String,
    channel_scope: String,
    role_scope: String,
    #[serde(flatten)]
    selections: HashMap<String, String>,
}

fn number(value: &str, min: i32, max: i32, name: &'static str) -> Result<i32, &'static str> {
    let parsed = value.parse::<i32>().map_err(|_| name)?;
    if (min..=max).contains(&parsed) {
        Ok(parsed)
    } else {
        Err(name)
    }
}

impl ManagementForm {
    pub(super) fn apply(
        &self,
        automod: &mut AutoModConfig,
        limits: &mut Limits,
        choices: &GuildChoices,
    ) -> Result<ExtraSettings, &'static str> {
        let Some(sensitivity) = Sensitivity::parse(&self.sensitivity) else {
            return Err("Choose a valid AutoMod sensitivity.");
        };
        automod.enabled = self.automod_enabled.is_some();
        automod.warnings_enabled = self.warnings_enabled.is_some();
        automod.timeouts_enabled = self.timeouts_enabled.is_some();
        automod.notify_owner = self.notify_owner.is_some();
        automod.notify_developers = self.notify_developers.is_some();
        automod.sensitivity = sensitivity;
        match self.log_channel.as_str() {
            "keep" => {}
            "none" => automod.log_channel_id = None,
            id => {
                let selected = id
                    .parse::<u64>()
                    .map_err(|_| "Choose a valid private log channel.")?;
                if !choices
                    .channels
                    .iter()
                    .any(|c| c.id == selected && c.private_log)
                {
                    return Err(
                        "The log channel must explicitly hide View Channel from @everyone.",
                    );
                }
                automod.log_channel_id = Some(selected);
            }
        }
        automod.moderate_timeout = Duration::from_secs(
            number(
                &self.moderate_minutes,
                1,
                2880,
                "Moderate timeout must be 1–2880 minutes.",
            )? as u64
                * 60,
        );
        automod.serious_timeout = Duration::from_secs(
            number(
                &self.serious_minutes,
                1,
                2880,
                "Serious timeout must be 1–2880 minutes.",
            )? as u64
                * 60,
        );
        automod.severe_timeout = Duration::from_secs(
            number(
                &self.severe_minutes,
                1,
                2880,
                "Severe timeout must be 1–2880 minutes.",
            )? as u64
                * 60,
        );
        automod.extreme_timeout = Duration::from_secs(
            number(
                &self.extreme_minutes,
                1,
                2880,
                "Extreme timeout must be 1–2880 minutes.",
            )? as u64
                * 60,
        );
        limits.user_daily = number(
            &self.user_daily,
            1,
            1000,
            "Per-user daily limit must be 1–1000.",
        )?;
        limits.guild_daily = number(
            &self.guild_daily,
            1,
            100_000,
            "Server daily limit must be 1–100000.",
        )?;
        limits.output_tokens = number(
            &self.output_tokens,
            32,
            4096,
            "Output token limit must be 32–4096.",
        )?;
        limits.concurrency = number(
            &self.concurrency,
            1,
            16,
            "Concurrent request limit must be 1–16.",
        )? as u32;
        limits.vision_enabled = Some(self.vision_enabled.is_some());
        limits.max_images = number(&self.max_images, 1, 3, "Image limit must be 1–3.")? as usize;
        limits.dm_vision_enabled = self.dm_vision_enabled.is_some();
        match self.channel_scope.as_str() {
            "keep" => {}
            "all" => limits.channels.clear(),
            "selected" => {
                limits.channels = selected_ids(&self.selections, "channel_", &choices.channels)?
            }
            _ => return Err("Choose whether provider AI is allowed in all or selected channels."),
        }
        match self.role_scope.as_str() {
            "keep" => {}
            "all" => limits.roles.clear(),
            "selected" => limits.roles = selected_ids(&self.selections, "role_", &choices.roles)?,
            _ => return Err("Choose whether provider AI is allowed for all or selected roles."),
        }
        let prompt = match self.prompt_action.as_str() {
            "keep" => PromptChange::Keep,
            "clear" => PromptChange::Clear,
            "replace" => {
                let value = self.ai_prompt.trim();
                if value.is_empty() || value.chars().count() > 2_000 || value.len() > 6_000 {
                    return Err("The server prompt must contain 1–2000 characters.");
                }
                PromptChange::Replace(value.to_owned())
            }
            _ => return Err("Choose how to update the server prompt."),
        };
        Ok(ExtraSettings {
            thinking: self.ai_thinking.is_some(),
            prompt,
        })
    }
}

fn selected_ids(
    selections: &HashMap<String, String>,
    prefix: &str,
    choices: &[Choice],
) -> Result<Vec<u64>, &'static str> {
    let mut ids = Vec::new();
    for (key, value) in selections {
        let Some(raw) = key.strip_prefix(prefix) else {
            continue;
        };
        if value != "on" {
            return Err("Invalid access selection.");
        }
        let id = raw
            .parse::<u64>()
            .map_err(|_| "Invalid access selection.")?;
        if !choices.iter().any(|choice| choice.id == id) {
            return Err("The selected channel or role is not in this server.");
        }
        ids.push(id);
    }
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() || ids.len() > 50 {
        return Err("Select between 1 and 50 channels or roles, or choose all.");
    }
    Ok(ids)
}

pub(super) struct ManagementView<'a> {
    pub name: &'a str,
    pub guild: u64,
    pub csrf: &'a str,
    pub page: &'a str,
    pub automod: &'a AutoModConfig,
    pub limits: &'a Limits,
    pub usage: &'a UsageSummary,
    pub provider: Option<&'a str>,
    pub approved: bool,
    pub thinking: bool,
    pub prompt: &'a str,
    pub choices: &'a GuildChoices,
}

fn choices_html(prefix: &str, choices: &[Choice], selected: &[u64]) -> String {
    if choices.is_empty() {
        return "<p class=\"empty\">No eligible items are available in this server.</p>"
            .to_string();
    }
    choices.iter().map(|choice| format!(
        "<label class=\"pick\"><input type=\"checkbox\" name=\"{prefix}_{}\" value=\"on\" {}><span>{}</span></label>",
        choice.id, checked(selected.contains(&choice.id)), esc(&choice.name)
    )).collect::<Vec<_>>().join("")
}

pub(super) fn render(view: &ManagementView<'_>) -> String {
    let name = esc(view.name);
    let csrf = esc(view.csrf);
    let page = esc(view.page);
    let automod = view.automod;
    let limits = view.limits;
    let local_status = if view.approved {
        "Approved"
    } else {
        "Not approved"
    };
    let local_class = if view.approved { "good" } else { "quiet" };
    let provider_status = view
        .provider
        .map(esc)
        .unwrap_or_else(|| "Not connected".to_string());
    let provider_class = if view.provider.is_some() {
        "good"
    } else {
        "quiet"
    };
    let automod_status = if automod.enabled { "On" } else { "Off" };
    let automod_class = if automod.enabled { "good" } else { "quiet" };
    let provider_usage = if view.provider.is_some() {
        format!(
            r#"<div class="usage-grid"><div><strong>{}</strong><span>Requests</span></div><div><strong>{}</strong><span>Successful</span></div><div><strong>{}</strong><span>Failed</span></div><div><strong>{} / {}</strong><span>Input / output tokens</span></div><div><strong>{}</strong><span>Image requests</span></div></div><p class="fine">Provider reports may omit token counts. These figures cover the last 30 days and exclude local Ollama requests.</p>"#,
            view.usage.requests,
            view.usage.successful,
            view.usage.failures,
            view.usage.input_tokens,
            view.usage.output_tokens,
            view.usage.vision_requests
        )
    } else {
        "<p class=\"empty\">No provider is connected, so provider usage is empty. Approved local AI can still answer server questions. Connect OpenAI, Claude, or Gemini with <code>/ai setup</code> if you want provider AI.</p>".to_string()
    };
    let sensitivity = ["low", "normal", "high"]
        .iter()
        .map(|value| option(value, automod.sensitivity.name()))
        .collect::<Vec<_>>()
        .join("");
    let channel_choices = choices_html("channel", &view.choices.channels, &limits.channels);
    let role_choices = choices_html("role", &view.choices.roles, &limits.roles);
    let saved_channels = if limits.channels.is_empty() {
        "All text channels".to_string()
    } else {
        format!("{} selected", limits.channels.len())
    };
    let saved_roles = if limits.roles.is_empty() {
        "All members".to_string()
    } else {
        format!("{} selected", limits.roles.len())
    };
    let log_name = automod
        .log_channel_id
        .and_then(|id| {
            view.choices
                .channels
                .iter()
                .find(|choice| choice.id == id)
                .map(|choice| format!("#{}", choice.name))
        })
        .unwrap_or_else(|| {
            automod.log_channel_id.map_or("Not set".to_string(), |id| {
                format!("Saved channel {id} is unavailable")
            })
        });
    let mut log_options = String::from(
        "<option value=\"keep\" selected>Keep current</option><option value=\"none\">No fallback channel</option>",
    );
    for choice in view
        .choices
        .channels
        .iter()
        .filter(|choice| choice.private_log)
    {
        log_options.push_str(&format!(
            "<option value=\"{}\">#{}</option>",
            choice.id,
            esc(&choice.name)
        ));
    }
    let prompt_preview: String = view.prompt.chars().take(2_000).collect();
    let prompt_note = if view.prompt.chars().count() > 2_000 {
        "The saved prompt is longer than this editor allows. Keeping it preserves the full text."
    } else {
        "Keep current is selected by default. Choose Replace to apply the text below, or Clear to remove the custom prompt."
    };
    let prompt = esc(&prompt_preview);
    format!(
        r##"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta name="theme-color" content="#0b1224"><title>Manage {name} | OmniCore</title><meta name="robots" content="noindex,nofollow,noarchive"><link rel="icon" type="image/svg+xml" href="/favicon.svg"><link rel="stylesheet" href="/assets/management.css?v=20261128"></head><body>
<a class="skip-link" href="#main">Skip to settings</a><header class="topbar"><a class="brand" href="/"><img src="/brand/omnicore-bot-mark.svg" width="32" height="32" alt=""><span>OmniCore</span></a><span class="topbar-note">Private server console</span><span class="session-label">One-use session · 10 minutes</span></header>
<div class="layout"><nav class="side-nav" aria-label="Management sections"><div class="nav-heading">Manage server</div><a href="#overview">Overview</a><a href="#local-ai">Local AI</a><a href="#provider-ai">Provider AI</a><a href="#access">AI access</a><a href="#automod">AutoMod</a><a href="#notifications">Notifications</a><div class="nav-footer">Server ID<br><code>{guild}</code></div></nav>
<main id="main"><div class="page-head"><p class="eyebrow">Server management</p><h1>{name}</h1><p>Review your server, choose what to change, then save once. The link closes after saving.</p></div>
<section id="overview" class="section overview" aria-labelledby="overview-title"><div class="section-heading"><div><p class="section-kicker">01 / Overview</p><h2 id="overview-title">Your server at a glance</h2></div></div><div class="status-grid"><div class="status-item"><span>Local AI</span><strong class="status {local_class}">{local_status}</strong></div><div class="status-item"><span>Provider AI</span><strong class="status {provider_class}">{provider_status}</strong></div><div class="status-item"><span>AutoMod</span><strong class="status {automod_class}">{automod_status}</strong></div></div><details class="usage-disclosure"><summary>Provider usage · last 30 days</summary>{provider_usage}</details></section>
<form method="post" action="/connect/management/{page}"><input type="hidden" name="csrf" value="{csrf}">
<section id="local-ai" class="section" aria-labelledby="local-title"><div class="section-heading"><div><p class="section-kicker">02 / Local AI</p><h2 id="local-title">Responses in this server</h2><p>These settings affect approved local Ollama replies when members mention OmniCore.</p></div></div>
<div class="setting-row"><div><h3>Model thinking</h3><p>Allow the local model to reason before responding. Turning it off is usually faster.</p></div><label class="switch"><input type="checkbox" name="ai_thinking" value="on" {thinking_checked}><span>Enable thinking</span></label></div>
<div class="setting-stack"><div><h3>Server prompt</h3><p>Give local AI instructions for this server. Existing conversation context may still influence replies until memory is cleared.</p></div><label class="field">What to do with the prompt<select name="prompt_action"><option value="keep" selected>Keep current</option><option value="replace">Replace with text below</option><option value="clear">Clear custom prompt</option></select></label><label class="field">Prompt text<textarea name="ai_prompt" rows="5" maxlength="2000" placeholder="Describe how OmniCore should respond in this server">{prompt}</textarea></label><p class="fine">{prompt_note} Maximum replacement: 2,000 characters.</p></div></section>
<section id="provider-ai" class="section" aria-labelledby="provider-title"><div class="section-heading"><div><p class="section-kicker">03 / Provider AI</p><h2 id="provider-title">Usage and image limits</h2><p>These limits apply to a connected provider. Local Ollama uses its own route.</p></div></div><div class="number-grid"><label class="field">Per member, per day<span>Provider requests each member may make</span><input type="number" name="user_daily" min="1" max="1000" required value="{user_daily}"></label><label class="field">Server, per day<span>Total provider requests across this server</span><input type="number" name="guild_daily" min="1" max="100000" required value="{guild_daily}"></label><label class="field">Output tokens<span>Maximum tokens in a provider reply</span><input type="number" name="output_tokens" min="32" max="4096" required value="{output_tokens}"></label><label class="field">Simultaneous requests<span>Provider requests that can run together</span><input type="number" name="concurrency" min="1" max="16" required value="{concurrency}"></label></div><div class="setting-row"><div><h3>Image understanding</h3><p>Allow attached or directly replied-to images when the selected provider model supports vision.</p></div><label class="switch"><input type="checkbox" name="vision_enabled" value="on" {vision_checked}><span>Allow vision</span></label></div><div class="number-grid compact"><label class="field">Images per request<input type="number" name="max_images" min="1" max="3" required value="{max_images}"></label></div><div class="setting-row"><div><h3>Owner DM vision</h3><p>Allow the server owner to use this server’s provider key for image questions in DMs.</p></div><label class="switch"><input type="checkbox" name="dm_vision_enabled" value="on" {dm_checked}><span>Allow owner DM vision</span></label></div><p class="fine">Provider requests may incur charges. To connect or change a provider and model, run <code>/ai setup</code> in Discord.</p></section>
<section id="access" class="section" aria-labelledby="access-title"><div class="section-heading"><div><p class="section-kicker">04 / AI access</p><h2 id="access-title">Where provider AI works</h2><p>Choose channels and roles for provider AI. Local AI permissions are managed separately.</p></div></div><div class="access-group"><h3>Allowed channels</h3><p>Currently: {saved_channels}. Keep current leaves the saved list unchanged.</p><div class="radio-row"><label><input type="radio" name="channel_scope" value="keep" checked> Keep current</label><label><input type="radio" name="channel_scope" value="all"> All text channels</label><label><input type="radio" name="channel_scope" value="selected"> Use checked channels</label></div><div class="pick-grid">{channel_choices}</div></div><div class="access-group"><h3>Allowed roles</h3><p>Currently: {saved_roles}. Keep current leaves the saved list unchanged.</p><div class="radio-row"><label><input type="radio" name="role_scope" value="keep" checked> Keep current</label><label><input type="radio" name="role_scope" value="all"> All members</label><label><input type="radio" name="role_scope" value="selected"> Use checked roles</label></div><div class="pick-grid">{role_choices}</div></div></section>
<section id="automod" class="section" aria-labelledby="automod-title"><div class="section-heading"><div><p class="section-kicker">05 / AutoMod</p><h2 id="automod-title">Moderation rules</h2><p>Control warnings and automatic timeouts for confirmed violations.</p></div></div><div class="setting-row"><div><h3>AutoMod</h3><p>Check new messages using the server’s moderation policy.</p></div><label class="switch"><input type="checkbox" name="automod_enabled" value="on" {automod_checked}><span>Enabled</span></label></div><div class="setting-row"><div><h3>Warnings</h3><p>Give a member a warning after a confirmed violation.</p></div><label class="switch"><input type="checkbox" name="warnings_enabled" value="on" {warnings_checked}><span>Enabled</span></label></div><div class="setting-row"><div><h3>Automatic timeouts</h3><p>After one warning, time out an eligible member for another confirmed violation.</p></div><label class="switch"><input type="checkbox" name="timeouts_enabled" value="on" {timeouts_checked}><span>Enabled</span></label></div><label class="field narrow">Sensitivity<select name="sensitivity">{sensitivity}</select><span>High catches more; low is more conservative.</span></label><details class="advanced"><summary>Timeout lengths</summary><div class="number-grid"><label class="field">Moderate · minutes<input type="number" name="moderate_minutes" min="1" max="2880" required value="{moderate_minutes}"></label><label class="field">Serious · minutes<input type="number" name="serious_minutes" min="1" max="2880" required value="{serious_minutes}"></label><label class="field">Severe · minutes<input type="number" name="severe_minutes" min="1" max="2880" required value="{severe_minutes}"></label><label class="field">Extreme · minutes<input type="number" name="extreme_minutes" min="1" max="2880" required value="{extreme_minutes}"></label></div></details></section>
<section id="notifications" class="section" aria-labelledby="notice-title"><div class="section-heading"><div><p class="section-kicker">06 / Notifications</p><h2 id="notice-title">Where alerts go</h2><p>Set who receives moderation alerts and a private fallback channel.</p></div></div><div class="setting-row"><div><h3>Notify server owner</h3><p>Send moderation alerts to the server owner.</p></div><label class="switch"><input type="checkbox" name="notify_owner" value="on" {owner_checked}><span>Enabled</span></label></div><div class="setting-row"><div><h3>Operator diagnostics</h3><p>Send diagnostic moderation alerts to OmniCore bot owners.</p></div><label class="switch"><input type="checkbox" name="notify_developers" value="on" {developers_checked}><span>Enabled</span></label></div><label class="field">Private fallback log channel<span>Current: {log_name}. Choose a channel only if it explicitly hides View Channel from @everyone.</span><select name="log_channel">{log_options}</select></label></section>
<div class="save-bar"><div><strong>Ready to apply changes?</strong><span>Saving closes this link. Run /management again to edit later.</span></div><button type="submit">Save server settings <span aria-hidden="true">→</span></button></div></form><footer><a href="/guide/owners/">Server owner guide</a><a href="/privacy/">Privacy</a><a href="/terms/">Terms</a></footer></main></div></body></html>"##,
        guild = view.guild,
        thinking_checked = checked(view.thinking),
        user_daily = limits.user_daily,
        guild_daily = limits.guild_daily,
        output_tokens = limits.output_tokens,
        concurrency = limits.concurrency,
        vision_checked = checked(limits.vision_enabled != Some(false)),
        max_images = limits.max_images,
        dm_checked = checked(limits.dm_vision_enabled),
        automod_checked = checked(automod.enabled),
        warnings_checked = checked(automod.warnings_enabled),
        timeouts_checked = checked(automod.timeouts_enabled),
        owner_checked = checked(automod.notify_owner),
        developers_checked = checked(automod.notify_developers),
        moderate_minutes = automod.moderate_timeout.as_secs() / 60,
        serious_minutes = automod.serious_timeout.as_secs() / 60,
        severe_minutes = automod.severe_timeout.as_secs() / 60,
        extreme_minutes = automod.extreme_timeout.as_secs() / 60,
        log_name = esc(&log_name),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form() -> ManagementForm {
        ManagementForm {
            csrf: "x".into(),
            automod_enabled: Some("on".into()),
            warnings_enabled: None,
            timeouts_enabled: Some("on".into()),
            notify_owner: None,
            notify_developers: None,
            log_channel: "keep".into(),
            sensitivity: "high".into(),
            moderate_minutes: "2".into(),
            serious_minutes: "10".into(),
            severe_minutes: "30".into(),
            extreme_minutes: "60".into(),
            user_daily: "50".into(),
            guild_daily: "500".into(),
            output_tokens: "1024".into(),
            concurrency: "3".into(),
            vision_enabled: Some("on".into()),
            max_images: "2".into(),
            dm_vision_enabled: None,
            ai_thinking: Some("on".into()),
            prompt_action: "keep".into(),
            ai_prompt: String::new(),
            channel_scope: "keep".into(),
            role_scope: "keep".into(),
            selections: HashMap::new(),
        }
    }

    #[test]
    fn validates_limits_and_preserves_unedited_settings() {
        let mut a = AutoModConfig::default();
        let mut l = Limits {
            channels: vec![123],
            vision_model: Some("model".to_string()),
            ..Default::default()
        };
        let form = form();
        let extra = form
            .apply(&mut a, &mut l, &GuildChoices::default())
            .unwrap();
        assert!(extra.thinking);
        assert_eq!(a.sensitivity, Sensitivity::High);
        assert!(!a.warnings_enabled);
        assert_eq!(l.output_tokens, 1024);
        assert_eq!(l.channels, vec![123]);
        assert_eq!(l.vision_model.as_deref(), Some("model"));
        let bad = ManagementForm {
            output_tokens: "9000".into(),
            ..form
        };
        assert!(bad.apply(&mut a, &mut l, &GuildChoices::default()).is_err());
    }

    #[test]
    fn accepts_only_current_guild_access_choices() {
        let choices = GuildChoices {
            channels: vec![Choice {
                id: 123,
                name: "general".into(),
                private_log: false,
            }],
            roles: vec![Choice {
                id: 456,
                name: "members".into(),
                private_log: false,
            }],
        };
        let mut form = form();
        form.channel_scope = "selected".into();
        form.role_scope = "selected".into();
        form.selections.insert("channel_123".into(), "on".into());
        form.selections.insert("role_456".into(), "on".into());
        let (mut a, mut l) = (AutoModConfig::default(), Limits::default());
        form.apply(&mut a, &mut l, &choices).unwrap();
        assert_eq!(l.channels, vec![123]);
        assert_eq!(l.roles, vec![456]);
        form.selections.insert("channel_789".into(), "on".into());
        assert!(form.apply(&mut a, &mut l, &choices).is_err());
    }

    #[test]
    fn form_decoder_keeps_named_choices() {
        let raw = "csrf=x&log_channel=keep&sensitivity=high&moderate_minutes=2&serious_minutes=10&severe_minutes=30&extreme_minutes=60&user_daily=50&guild_daily=500&output_tokens=1024&concurrency=3&max_images=2&prompt_action=keep&ai_prompt=&channel_scope=selected&role_scope=keep&channel_123=on";
        let form: ManagementForm = serde_urlencoded::from_str(raw).unwrap();
        assert_eq!(
            form.selections.get("channel_123").map(String::as_str),
            Some("on")
        );
    }

    #[test]
    fn escapes_server_and_model_names_in_management_page() {
        let a = AutoModConfig::default();
        let l = Limits::default();
        let u = UsageSummary::default();
        let choices = GuildChoices::default();
        let html = render(&ManagementView {
            name: "<script>alert(1)</script>",
            guild: 42,
            csrf: "csrf",
            page: "page",
            automod: &a,
            limits: &l,
            usage: &u,
            provider: Some("model\" onfocus=\"alert(1)"),
            approved: true,
            thinking: false,
            prompt: "",
            choices: &choices,
        });
        assert!(html.contains("&lt;script&gt;"));
        assert!(!html.contains("<script>alert(1)</script>"));
        assert!(html.contains("model&quot; onfocus=&quot;alert(1)"));
        assert!(html.contains("action=\"/connect/management/page\""));
    }
}
