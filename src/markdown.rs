//! Nolan-owned YAML headers, separate from the Markdown sent to agents.
use crate::{
    policy::{self, Scope},
    store::Note,
};
use anyhow::{Context, Result, ensure};
use jiff::Timestamp;
use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};
use std::{collections::BTreeMap, fs, path::Path};
use uuid::Uuid;

/// The format marker distinguishes managed metadata from ordinary Markdown or YAML examples.
const FORMAT: u8 = 1;
/// Allow space for dates and counters without reducing the 16 KiB note body limit.
pub const TOPIC_OVERHEAD: u64 = 2048;
/// A 4 KiB global notebook can hold hundreds of short sections with individual counters.
pub const GLOBAL_OVERHEAD: u64 = 256 * 1024;

/// Usage records successful explicit recalls, not guesses about how an agent used the text.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Metadata {
    /// Persistent identity, separate from the filename and optimistic revision.
    #[serde(
        default,
        deserialize_with = "parse_id",
        skip_serializing_if = "Option::is_none"
    )]
    pub id: Option<Uuid>,
    /// Original creation time, unknown on some filesystems for pre-header notes.
    created_at: Option<Timestamp>,
    /// Last content change through Nolan, independent of usage writes.
    updated_at: Timestamp,
    /// Replacements that actually changed the note body, excluding initial creation.
    update_count: u64,
    /// Full lookups by ID in writable sessions.
    read_count: u64,
    /// Most recent counted retrieval, or null until the first one.
    last_read_at: Option<Timestamp>,
}

/// The first front-matter draft stored the filename slug in `id`, not a UUID.
fn parse_id<'de, D: Deserializer<'de>>(input: D) -> Result<Option<Uuid>, D::Error> {
    let value = String::deserialize(input)?;
    if let Ok(id) = Uuid::try_parse(&value) {
        return Ok(Some(id));
    }
    policy::slug(&value).map_err(serde::de::Error::custom)?;
    Ok(None)
}

impl Default for Metadata {
    /// Start a fresh note without manufacturing a first read or edit.
    fn default() -> Self {
        let now = Timestamp::now();
        Self {
            id: None,
            created_at: Some(now),
            updated_at: now,
            update_count: 0,
            read_count: 0,
            last_read_at: None,
        }
    }
}

impl Metadata {
    /// Use the original file's timestamps before replacing a legacy file for the first time.
    pub fn legacy(path: &Path) -> Result<Self> {
        let file = fs::symlink_metadata(path)?;
        Ok(Self {
            created_at: file.created().ok().and_then(|time| time.try_into().ok()),
            updated_at: file.modified()?.try_into()?,
            ..Self::default()
        })
    }

    /// Allocate once, only on a write. Listing old Markdown never invents transient IDs.
    pub fn identify(&mut self) -> Uuid {
        *self.id.get_or_insert_with(Uuid::now_v7)
    }

    /// Advance the content revision without losing accumulated reads.
    pub fn edited(&mut self) {
        self.updated_at = Timestamp::now();
        self.update_count = self.update_count.saturating_add(1);
    }

    /// A counter write must never make an old note look recently edited.
    pub fn recalled(&mut self) {
        self.last_read_at = Some(Timestamp::now());
        self.read_count = self.read_count.saturating_add(1);
    }

    /// Rank managed notes by their content date, not the time a reader touched the file.
    pub fn content_time(&self) -> Option<Timestamp> {
        self.id.map(|_| self.updated_at)
    }

    /// Only content events belong to the optimistic concurrency token.
    pub fn revision(&self) -> (Option<Timestamp>, Timestamp, u64) {
        (self.created_at, self.updated_at, self.update_count)
    }
}

/// The filename is authoritative, even if a user renames a topic by hand.
#[derive(Serialize, Deserialize)]
struct Topic {
    /// Storage schema, independent of the installed CLI version.
    nolan: u8,
    /// Notebook kind, not an authorization grant.
    scope: Scope,
    /// Human-readable topic name; earlier headers used `id` for this instead.
    #[serde(default)]
    slug: String,
    /// Keep the common fields at the top level in a standalone note.
    #[serde(flatten)]
    metadata: Metadata,
}

/// Project indexes are derived. Global indexes also carry the per-section history.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Index {
    /// Storage schema version.
    nolan: u8,
    /// Determines whether the links point to files or headings.
    scope: Scope,
    /// Time the index was rendered, not a content timestamp.
    generated_at: Timestamp,
    /// Number of linked notes at generation time.
    note_count: usize,
    /// Global preferences share one file, so their counters are keyed by slug.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    notes: BTreeMap<String, Metadata>,
}

/// Strip only Nolan's envelope. Keep all other Markdown, including horizontal rules, literal.
fn split<T: DeserializeOwned>(raw: &str) -> Result<(Option<T>, &str)> {
    let Some(rest) = raw
        .strip_prefix("---\n")
        .or_else(|| raw.strip_prefix("---\r\n"))
    else {
        return Ok((None, raw));
    };
    if !rest.starts_with("nolan:") {
        return Ok((None, raw));
    }
    let mut offset = 0;
    for line in rest.split_inclusive('\n') {
        if line.trim_end() == "---" {
            let header = serde_yaml_ng::from_str(&rest[..offset])
                .map_err(|_| anyhow::anyhow!("invalid Nolan front matter"))?;
            return Ok((Some(header), &rest[offset + line.len()..]));
        }
        offset += line.len();
    }
    anyhow::bail!("unterminated Nolan front matter")
}

/// Extract one topic's statistics without interpreting a second header in the body.
pub fn parse_topic<'a>(path: &Path, raw: &'a str) -> Result<(Metadata, &'a str)> {
    let (header, body) = split::<Topic>(raw)?;
    let Some(header) = header else {
        return Ok((Metadata::legacy(path)?, body));
    };
    ensure!(header.nolan == FORMAT, "unsupported Nolan format");
    Ok((header.metadata, body))
}

/// Preserve authoritative sections, even when the editor has made the link list stale.
pub fn parse_global(raw: &str) -> Result<(BTreeMap<String, Metadata>, &str)> {
    let (header, mut body) = split::<Index>(raw)?;
    let Some(header) = header else {
        return Ok((BTreeMap::new(), raw));
    };
    ensure!(
        header.nolan == FORMAT && header.scope == Scope::Global,
        "invalid global index"
    );
    // Never silently discard prose that someone placed above the first section.
    for line in body.split_inclusive('\n') {
        if line.trim_start().starts_with("## ") {
            break;
        }
        ensure!(
            line.trim().is_empty()
                || line.trim_end() == "# Global memory"
                || line.starts_with("- ["),
            "unexpected global index content"
        );
        body = &body[line.len()..];
    }
    Ok((header.notes, body))
}

/// Serialize trusted fields only. A model-supplied body cannot override this header.
fn header(value: &impl Serialize) -> Result<String> {
    let yaml = serde_yaml_ng::to_string(value).context("cannot format Nolan metadata")?;
    Ok(format!("---\n{yaml}---\n"))
}

/// Preserve the original body bytes on counter-only writes.
pub fn topic(note: &Note, scope: Scope, body: &str) -> Result<String> {
    let mut text = header(&Topic {
        nolan: FORMAT,
        scope,
        slug: note.slug.clone(),
        metadata: note.metadata.clone(),
    })?;
    ensure!(
        text.len() as u64 <= TOPIC_OVERHEAD,
        "topic header too large"
    );
    text.push_str(body);
    Ok(text)
}

/// Compare a derived project index without churning its generation timestamp on each migration.
pub fn current_index(raw: &str, expected: &str) -> Result<bool> {
    let (Some(index), body) = split::<Index>(raw)? else {
        return Ok(false);
    };
    ensure!(
        index.nolan == FORMAT && index.scope == Scope::Project,
        "invalid project index"
    );
    let (generated, links) = split::<Index>(expected)?;
    Ok(generated.is_some_and(|new| new.note_count == index.note_count) && body == links)
}

/// Build a navigable table of contents without changing the compact agent preview format.
pub fn index(notes: &[Note], scope: Scope) -> Result<String> {
    let global = scope == Scope::Global;
    let mut text = header(&Index {
        nolan: FORMAT,
        scope,
        generated_at: Timestamp::now(),
        note_count: notes.len(),
        notes: if global {
            notes
                .iter()
                .map(|n| (n.slug.clone(), n.metadata.clone()))
                .collect()
        } else {
            BTreeMap::new()
        },
    })?;
    text.push_str(if global {
        "# Global memory\n\n"
    } else {
        "# Project memory\n\n"
    });
    for note in notes {
        let id = &note.slug;
        if global {
            text.push_str(&format!("- [{id}](#{id})\n"));
        } else {
            text.push_str(&format!("- [{id}]({id}.md) — {}\n", note.summary()));
        }
    }
    if global {
        text.push('\n');
        ensure!(
            text.len() as u64 <= GLOBAL_OVERHEAD,
            "global header too large"
        );
    }
    Ok(text)
}
