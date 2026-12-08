//! Host proposals that write whole files (plan 57 §8): a report block, a new
//! report, tracker entries. The host works out each file's new text; the
//! assistant shows it as a diff on the same card as a journal proposal, and
//! writes it only when the user approves.
//!
//! - **Staging** is the host's ([`FileStager::stage`]): it reads each file
//!   with its [`Revision`], works out the new text, and checks it (the
//!   report parses, the entry reads back). Nothing is written.
//! - **Approval** writes every file only if each is still exactly what was
//!   staged (or still absent, for a new file); else the host stages it again
//!   and the user reviews it again, as for a journal proposal. All files or
//!   none: a write that fails puts back the ones already written.
//! - **Undo** is the usual changeset: the bytes before are kept, and a file
//!   the proposal created is removed again if it still holds what was
//!   written.
//!
//! A failed check means no approval (A10), as everywhere.

use std::sync::Arc;

use ledgeline_core::vault::{Revision, VaultPath};

use crate::AssistantHost;
use crate::proposal::{Check, FileChange, ProposalInput, Staged};
use crate::session::ProposalState;
use crate::tools::{ToolContext, ToolError, ToolOutput};

/// One file a host proposal writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedFile {
    /// Its place in the books' vault (relative to the folder).
    pub path: VaultPath,
    /// Its text and revision as read for staging; `None` for a new file.
    pub before: Option<(String, Revision)>,
    /// What it would hold.
    pub after: String,
}

/// One check on a host proposal. `ok: None` = not run (never blocks).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileCheck {
    pub name: String,
    pub ok: Option<bool>,
    pub detail: String,
    /// Advice, not a check.
    pub note: bool,
}

impl FileCheck {
    /// A check that passed.
    #[must_use]
    pub fn passed(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ok: Some(true),
            detail: String::new(),
            note: false,
        }
    }

    /// A check that failed, with why.
    #[must_use]
    pub fn failed(name: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ok: Some(false),
            detail: detail.into(),
            note: false,
        }
    }

    /// Advice that never blocks.
    #[must_use]
    pub fn note(name: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ok: None,
            detail: detail.into(),
            note: true,
        }
    }
}

/// A host proposal, staged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileStaging {
    /// A short title for the card.
    pub title: String,
    pub rationale: String,
    /// One line per item the user may pick (a block, an entry).
    pub lines: Vec<String>,
    pub files: Vec<StagedFile>,
    pub checks: Vec<FileCheck>,
    /// The report it writes, for the card's "Open report".
    pub report: Option<String>,
}

/// Stages one host proposal. Kept with the proposal, so approval can stage
/// it again when the files changed, or stage the items the user picked.
pub trait FileStager: Send + Sync {
    /// `block`, `report` or `entries`: what the card calls it.
    fn kind(&self) -> &'static str;
    /// The tool that made it, named in messages to the model.
    fn tool(&self) -> &'static str;
    /// Read the files as they are now and work out the change for the
    /// items `selection` picks (all when `None`). Blocking; writes nothing.
    ///
    /// # Errors
    /// Why it can't be staged, as a sentence for the model.
    fn stage(
        &self,
        host: &dyn AssistantHost,
        selection: Option<&[usize]>,
    ) -> Result<FileStaging, String>;
}

/// What a session keeps for a host proposal besides its [`Staged`] body.
pub(crate) struct FileProposal {
    pub(crate) stager: Arc<dyn FileStager>,
    pub(crate) report: Option<String>,
    pub(crate) lines: Vec<String>,
    /// Each staged file's revision (parallel to [`Staged::files`]); `None`
    /// for a file the proposal creates.
    pub(crate) bases: Vec<Option<Revision>>,
}

impl std::fmt::Debug for FileProposal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileProposal")
            .field("kind", &self.stager.kind())
            .field("report", &self.report)
            .field("lines", &self.lines)
            .finish_non_exhaustive()
    }
}

/// Stage `stager` on `host` for `selection` and shape it as a proposal.
/// Blocking.
pub(crate) fn stage(
    host: &dyn AssistantHost,
    stager: &Arc<dyn FileStager>,
    selection: Option<&[usize]>,
) -> Result<(ProposalInput, Staged, FileProposal), String> {
    let staging = stager.stage(host, selection)?;
    if staging.lines.is_empty() {
        return Err("there is nothing to change".to_string());
    }
    let picked: Vec<usize> = match selection {
        Some(picked) => {
            let mut picked = picked.to_vec();
            picked.sort_unstable();
            picked.dedup();
            picked
        }
        None => (0..staging.lines.len()).collect(),
    };
    let mut bases = Vec::new();
    let files: Vec<FileChange> = staging
        .files
        .into_iter()
        .filter(|file| file.before.as_ref().map(|(text, _)| text) != Some(&file.after))
        .map(|file| {
            let id = file.path.to_string();
            let (before, base) = match file.before {
                Some((text, revision)) => (text, Some(revision)),
                None => (String::new(), None),
            };
            bases.push(base);
            let diff = similar::TextDiff::from_lines(&before, &file.after)
                .unified_diff()
                .context_radius(3)
                .header(&id, &id)
                .to_string();
            FileChange {
                id,
                path: file.path,
                before,
                after: file.after,
                diff: host.redact(&diff),
            }
        })
        .collect();
    let checks = staging
        .checks
        .into_iter()
        .map(|check| Check {
            name: check.name,
            ok: check.ok,
            detail: check.detail,
            declared: false,
            note: check.note,
        })
        .collect();
    let base = bases
        .iter()
        .map(|b| {
            b.as_ref()
                .map_or_else(|| "new".to_string(), |r| r.fingerprint.token())
        })
        .collect::<Vec<_>>()
        .join(",");
    Ok((
        ProposalInput {
            title: staging.title,
            rationale: staging.rationale,
            edits: Vec::new(),
            invariants: Vec::new(),
        },
        Staged {
            files,
            checks,
            base,
            selection: picked,
        },
        FileProposal {
            stager: Arc::clone(stager),
            report: staging.report,
            lines: staging.lines,
            bases,
        },
    ))
}

/// Stage `stager`'s proposal, show it to the user, and tell the model how
/// it went. With `revises`, it replaces that open proposal of the same kind.
///
/// # Errors
/// A sentence for the model: why it couldn't be staged, or a bad `revises`.
pub async fn propose(
    ctx: &ToolContext,
    stager: Arc<dyn FileStager>,
    revises: Option<&str>,
) -> Result<ToolOutput, ToolError> {
    let tool = stager.tool();
    let old = match revises.map(str::trim).filter(|id| !id.is_empty()) {
        Some(id) => {
            let old = ctx
                .session
                .proposal(id)
                .ok_or_else(|| ToolError(format!("no proposal \"{id}\"")))?;
            if !matches!(old.state, ProposalState::Pending | ProposalState::SentBack) {
                return Err(ToolError(format!(
                    "proposal {id} is no longer open; call {tool} without revises"
                )));
            }
            if old.files.as_ref().map(|f| f.stager.kind()) != Some(stager.kind()) {
                return Err(ToolError(format!(
                    "proposal {id} isn't a {} proposal; revise it with the tool that made it",
                    stager.kind()
                )));
            }
            Some(old.id)
        }
        None => None,
    };
    let host = ctx.state.clone();
    let staging = Arc::clone(&stager);
    let staged = tokio::task::spawn_blocking(move || stage(&*host, &staging, None))
        .await
        .map_err(|_| ToolError("staging failed".to_string()))?
        .map_err(|message| {
            ToolError(format!(
                "{message}\nNothing was staged or written. Fix only what is named above and \
                 call {tool} again."
            ))
        })?;
    let (input, staged, files) = staged;
    let (id, output) =
        crate::tools::propose::record_with(ctx, input, staged, Some(Arc::new(files)));
    if let Some(old) = old {
        let state = ProposalState::Superseded { by: id };
        ctx.session
            .update_proposal(&old, |p| p.state = state.clone());
        ctx.session
            .log(crate::session::EventBody::ProposalState { id: old, state });
    }
    Ok(output)
}
