use std::{env, fs, path::PathBuf, process::Command, time::Duration};

use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::{Client, header};
use serde_json::{Value, json};
use tokio::sync::mpsc::Sender;

use crate::{Message, history};

#[derive(Clone, Debug)]
pub struct Pull {
    pub repo: String,
    pub number: u32,
    pub title: String,
    pub author: String,
}

fn repo_name(remote: &str) -> Option<String> {
    let remote = remote.trim().trim_end_matches('/');
    let remote = remote.strip_suffix(".git").unwrap_or(remote);
    let name = [
        "https://github.com/",
        "git@github.com:",
        "ssh://git@github.com/",
        "git://github.com/",
    ]
    .iter()
    .find_map(|prefix| remote.strip_prefix(prefix))?;
    valid(name).then(|| name.to_owned())
}

fn valid(name: &str) -> bool {
    name.split_once('/').is_some_and(|(owner, repo)| {
        [owner, repo].into_iter().all(|part| {
            !matches!(part, "" | "." | "..")
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
        })
    })
}

fn infer() -> Option<String> {
    for (tool, args) in [
        ("git", &["remote", "-v"][..]),
        ("jj", &["git", "remote", "list"][..]),
    ] {
        let Ok(output) = Command::new(tool).args(args).output() else {
            continue;
        };
        let text = String::from_utf8_lossy(&output.stdout);
        let mut fallback = None;
        for line in text.lines() {
            let mut fields = line.split_whitespace();
            let remote = fields.next();
            if let Some(name) = fields.next().and_then(repo_name) {
                if remote == Some("origin") {
                    return Some(name);
                }
                fallback.get_or_insert(name);
            }
        }
        if fallback.is_some() {
            return fallback;
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn keyring(user: &str) -> Option<Vec<u8>> {
    use dbus_secret_service::{EncryptionType, SecretService};
    let service = SecretService::connect(EncryptionType::Dh).ok()?;
    let items = service
        .search_items([("service", "gh:github.com"), ("username", user)].into())
        .ok()?;
    if let Some(item) = items.unlocked.first() {
        return item.get_secret().ok();
    }
    let item = items.locked.first()?;
    item.unlock().ok()?;
    item.get_secret().ok()
}

#[cfg(target_os = "macos")]
fn keyring(user: &str) -> Option<Vec<u8>> {
    security_framework::passwords::get_generic_password("gh:github.com", user).ok()
}

fn decode(bytes: Vec<u8>) -> Option<String> {
    let text = String::from_utf8(bytes).ok()?;
    match text.strip_prefix("go-keyring-base64:") {
        Some(encoded) => String::from_utf8(STANDARD.decode(encoded).ok()?).ok(),
        None => Some(text),
    }
}

fn token() -> Result<String> {
    for key in ["GH_TOKEN", "GITHUB_TOKEN"] {
        if let Ok(value) = env::var(key)
            && !value.is_empty()
        {
            return Ok(value);
        }
    }
    let config = env::var_os("GH_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| env::var_os("XDG_CONFIG_HOME").map(|dir| PathBuf::from(dir).join("gh")))
        .or_else(|| env::var_os("HOME").map(|dir| PathBuf::from(dir).join(".config/gh")));
    let hosts = config
        .and_then(|dir| fs::read(dir.join("hosts.yml")).ok())
        .and_then(|bytes| serde_yaml::from_slice::<serde_yaml::Value>(&bytes).ok())
        .unwrap_or_default();
    let host = &hosts["github.com"];
    let user = host["user"].as_str().unwrap_or("");
    for entry in [&host["users"][user], host] {
        if let Some(value) = entry["oauth_token"]
            .as_str()
            .filter(|value| !value.is_empty())
        {
            return Ok(value.to_string());
        }
    }
    let secret = keyring(user).or_else(|| if user.is_empty() { None } else { keyring("") });
    secret
        .and_then(decode)
        .filter(|text| !text.is_empty())
        .context("No GitHub credential found. Sign in with gh or set GH_TOKEN.")
}

fn client() -> Result<Client> {
    let mut headers = header::HeaderMap::new();
    let mut auth = header::HeaderValue::from_str(&format!("Bearer {}", token()?))?;
    auth.set_sensitive(true);
    headers.insert(header::AUTHORIZATION, auth);
    Ok(Client::builder()
        .user_agent(concat!("hunk/", env!("CARGO_PKG_VERSION")))
        .default_headers(headers)
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(30))
        .build()?)
}

pub fn run(
    number: Option<u32>,
    repo: Option<String>,
    fresh: bool,
    sender: &Sender<Message>,
) -> Result<()> {
    let repo = repo.or_else(infer);
    if let Some(name) = &repo {
        ensure!(valid(name), "Expected OWNER/REPO");
    }
    if let (Some(name), Some(number)) = (&repo, number) {
        let scope = history::scope(&[
            b"github",
            name.to_ascii_lowercase().as_bytes(),
            &number.to_le_bytes(),
        ]);
        history::start(Ok(scope), fresh, sender);
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let client = client()?;
    runtime.block_on(async {
        if let Some(number) = number {
            let name = repo.context("No GitHub remote. Use pr NUMBER -R OWNER/REPO.")?;
            let details = async {
                let info = metadata(&client, &name, number).await;
                let _ = sender.send(Message::Info(info)).await;
            };
            let changes = async {
                let result = patch(&client, &name, number, sender).await;
                let _ = sender.send(Message::Done(result)).await;
            };
            tokio::join!(changes, details);
            Ok(())
        } else {
            let pulls = picker(&client, repo.as_deref()).await?;
            sender.send(Message::Pulls(pulls)).await?;
            Ok(())
        }
    })
}

async fn patch(client: &Client, repo: &str, number: u32, sender: &Sender<Message>) -> Result<()> {
    let mut response = client
        .get(format!(
            "https://api.github.com/repos/{repo}/pulls/{number}"
        ))
        .header(header::ACCEPT, "application/vnd.github.diff")
        .send()
        .await?
        .error_for_status()?;
    while let Some(bytes) = response.chunk().await? {
        sender.send(Message::Data(bytes)).await?;
    }
    Ok(())
}

async fn graphql(client: &Client, query: &str, variables: Value) -> Result<Value> {
    let result = client
        .post("https://api.github.com/graphql")
        .json(&json!({"query":query,"variables":variables}))
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    if let Some(error) = result["errors"][0]["message"].as_str() {
        bail!("{error}");
    }
    Ok(result["data"].clone())
}

async fn picker(client: &Client, repo: Option<&str>) -> Result<Vec<Pull>> {
    let scope = repo.map(|name| format!("repo:{name}")).unwrap_or_default();
    let query = r#"query($mine:String!, $requests:String!) {
        mine:search(query:$mine, type:ISSUE, first:100) { nodes { ...summary } }
        requests:search(query:$requests, type:ISSUE, first:100) { nodes { ...summary } }
    }
    fragment summary on PullRequest { number title author { login } repository { nameWithOwner } }"#;
    let data = graphql(
        client,
        query,
        json!({
            "mine":format!("is:pr is:open author:@me {scope} sort:updated-desc"),
            "requests":format!("is:pr is:open review-requested:@me {scope} sort:updated-desc"),
        }),
    )
    .await?;
    let mut list = Vec::<Pull>::new();
    for group in ["requests", "mine"] {
        for entry in data[group]["nodes"].as_array().into_iter().flatten() {
            let Some(number) = entry["number"].as_u64() else {
                continue;
            };
            let number = number as u32;
            let repo = entry["repository"]["nameWithOwner"]
                .as_str()
                .unwrap_or_default();
            if list
                .iter()
                .any(|pull| pull.number == number && pull.repo == repo)
            {
                continue;
            }
            list.push(Pull {
                number,
                repo: repo.into(),
                title: entry["title"].as_str().unwrap_or_default().into(),
                author: entry["author"]["login"].as_str().unwrap_or("ghost").into(),
            });
        }
    }
    Ok(list)
}

async fn metadata(client: &Client, repo: &str, number: u32) -> Result<String> {
    let (owner, name) = repo.split_once('/').unwrap();
    let data = graphql(
        client,
        r#"query($owner:String!, $name:String!, $number:Int!) {
        repository(owner:$owner, name:$name) {
            pullRequest(number:$number) {
                title body author { login } headRefName baseRefName reviewDecision
                labels(first:100) { nodes { name } }
                commits(last:1) { nodes { commit { statusCheckRollup { state } } } }
            }
        }
    }"#,
        json!({"owner":owner,"name":name,"number":number}),
    )
    .await?;
    let pull = &data["repository"]["pullRequest"];
    ensure!(!pull.is_null(), "Pull request not found");
    let labels = pull["labels"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|label| label["name"].as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let status = &pull["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["state"];
    Ok(format!(
        "{repo} #{number}  {}\n@{}  {} → {}\nReview: {}    CI: {}\nLabels: {}\n\n{}",
        pull["title"].as_str().unwrap_or_default(),
        pull["author"]["login"].as_str().unwrap_or("ghost"),
        pull["headRefName"].as_str().unwrap_or("?"),
        pull["baseRefName"].as_str().unwrap_or("?"),
        pull["reviewDecision"].as_str().unwrap_or("none"),
        status.as_str().unwrap_or("none"),
        labels,
        pull["body"].as_str().unwrap_or_default()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn credentials_and_remotes() {
        assert_eq!(
            decode(b"go-keyring-base64:dGVzdA==".to_vec()).unwrap(),
            "test"
        );
        assert_eq!(
            repo_name("git@github.com:user/repo.git").unwrap(),
            "user/repo"
        );
        assert_eq!(
            repo_name("https://github.com/user/repo").unwrap(),
            "user/repo"
        );
        assert!(repo_name("https://example.com/user/repo").is_none());
        assert!(!valid("user/repo?x"));
    }
}
