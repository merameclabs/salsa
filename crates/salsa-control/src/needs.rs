//! What a service principal still needs before a call of its own on a target works, and before a
//! task it gives does, in the order to do it: `salsa principal check`'s lines, and the app's
//! (`admin_principal_needs`).
//!
//! A refusal tells the principal no more than its own roles, since whether a target it may not use
//! is there isn't its to know. Whoever may read the store, or is an admin, hears the rest here. It
//! reads alone.

use std::collections::BTreeSet;

use anyhow::Result;

use crate::groups;
use crate::providers::Provider;
use crate::store::Store;

/// One thing it needs: `text` says how it is met, or why it isn't, and `mend` what to do then.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Need {
    /// `principal`, `target`, `role` or `provider`.
    pub what: &'static str,
    pub text: String,
    /// `None`: it is met.
    pub mend: Option<Mend>,
}

/// What to do about something missing. The CLI says it as a command, the app as a button.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mend {
    AddPrincipal,
    AddTarget,
    /// Give the principal this role, the first of those that would do.
    Grant(String),
    /// Give the target a role: none may use it.
    TargetRoles,
    AddProvider,
    /// This LLM provider's API key.
    ProviderKey(String),
    /// Give this LLM provider a role: none may use it.
    ProviderRoles(String),
}

impl Mend {
    /// Its name in the REST API.
    pub fn name(&self) -> &'static str {
        match self {
            Self::AddPrincipal => "add_principal",
            Self::AddTarget => "add_target",
            Self::Grant(_) => "grant_role",
            Self::TargetRoles => "target_roles",
            Self::AddProvider => "add_provider",
            Self::ProviderKey(_) => "provider_key",
            Self::ProviderRoles(_) => "provider_roles",
        }
    }

    /// The role to give, or the provider to change, when it names one.
    pub fn subject(&self) -> Option<&str> {
        match self {
            Self::Grant(of) | Self::ProviderKey(of) | Self::ProviderRoles(of) => Some(of),
            _ => None,
        }
    }
}

/// `Ok` with how a need is met, or `Err` with why it isn't and what to do.
type Found = Result<String, (String, Mend)>;

fn need(what: &'static str, found: Found) -> Need {
    let (text, mend) = match found {
        Ok(text) => (text, None),
        Err((text, mend)) => (text, Some(mend)),
    };
    Need { what, text, mend }
}

/// What the principal `name` needs to work on `target`, and to give a task to one of Salsa's agents
/// there, with `provider` when one is named.
pub fn of(store: &Store, name: &str, target: &str, provider: Option<&str>) -> Result<Vec<Need>> {
    let principal = store.principal_named(name)?;
    let roles: BTreeSet<String> = principal.iter().flat_map(|p| p.roles.clone()).collect();
    let mut needs = vec![need(
        "principal",
        match &principal {
            Some(p) => Ok(format!("{name}, whose key is {}", p.jkt)),
            None => Err((
                format!("no service principal is named {name}"),
                Mend::AddPrincipal,
            )),
        },
    )];

    // The roles that may use the target: its own, its folder's, and those of the folders above.
    let admits: Option<BTreeSet<String>> = match store.admin_target(target)? {
        None => None,
        Some(found) => {
            let mut admits: BTreeSet<String> = found.entry.roles.into_iter().collect();
            let of_folders = store.group_roles()?;
            for path in groups::and_above(found.entry.group.as_deref().unwrap_or_default()) {
                admits.extend(of_folders.get(path).into_iter().flatten().cloned());
            }
            Some(admits)
        }
    };
    needs.push(need(
        "target",
        match &admits {
            Some(_) => Ok(target.to_owned()),
            None => Err((format!("no target is named {target}"), Mend::AddTarget)),
        },
    ));
    if let Some(admits) = &admits {
        needs.push(need(
            "role",
            shared(name, &roles, target, admits, Mend::TargetRoles),
        ));
    }
    needs.push(need(
        "provider",
        for_tasks(name, &roles, &store.providers()?, provider),
    ));
    Ok(needs)
}

/// That `name`, with `roles`, has one of the roles `thing` admits; `none` is what to do when it
/// admits no role at all.
fn shared(
    name: &str,
    roles: &BTreeSet<String>,
    thing: &str,
    admits: &BTreeSet<String>,
    none: Mend,
) -> Found {
    let both: Vec<&str> = roles.intersection(admits).map(String::as_str).collect();
    if !both.is_empty() {
        return Ok(format!("{}, which {thing} admits", both.join(", ")));
    }
    let has = if roles.is_empty() {
        format!("{name} has no role")
    } else {
        format!("{name} has {}", joined(roles))
    };
    Err(match admits.first() {
        Some(role) => (
            format!(
                "{has}, and {thing} admits {}. Give {name} a role it admits, and with it all else \
                 that role may use",
                joined(admits)
            ),
            Mend::Grant(role.clone()),
        ),
        None => (
            format!("{has}, and {thing} admits no role, so nobody may use it"),
            none,
        ),
    })
}

/// That `name` may give a task to one of Salsa's agents: a provider with its key set that admits
/// one of its roles, `wanted` when one is named.
fn for_tasks(
    name: &str,
    roles: &BTreeSet<String>,
    providers: &[Provider],
    wanted: Option<&str>,
) -> Found {
    let asked: Vec<&Provider> = providers
        .iter()
        .filter(|p| wanted.is_none_or(|w| p.name == w))
        .collect();
    let admits = |p: &Provider| -> BTreeSet<String> { p.settings.roles.iter().cloned().collect() };
    let usable: Vec<&Provider> = asked
        .iter()
        .copied()
        .filter(|p| !roles.is_disjoint(&admits(p)))
        .collect();
    let keyed: Vec<&str> = usable
        .iter()
        .filter(|p| p.key_updated_at != 0)
        .map(|p| p.name.as_str())
        .collect();
    match (asked.first(), usable.first(), keyed.as_slice()) {
        (_, _, [one]) => Ok(format!("{one}, for the tasks it gives Salsa's agents")),
        (_, _, [_, _, ..]) => Ok(format!(
            "{}: a task names the one it wants",
            keyed.join(", ")
        )),
        (_, Some(p), []) => Err((
            format!("{} has no API key", p.name),
            Mend::ProviderKey(p.name.clone()),
        )),
        // The first that admits a role at all, since a grant is then all it takes.
        (Some(first), None, []) => {
            let p = asked
                .iter()
                .find(|p| !p.settings.roles.is_empty())
                .unwrap_or(first);
            let none = Mend::ProviderRoles(p.name.clone());
            shared(name, roles, &p.name, &admits(p), none).map_err(|(why, mend)| {
                (
                    format!("for the tasks it gives Salsa's agents: {why}"),
                    mend,
                )
            })
        }
        (None, _, _) => Err((
            match wanted {
                Some(w) => format!("no LLM provider is named {w}"),
                None => "no LLM provider is set up, which only the tasks it gives Salsa's agents \
                         need"
                    .to_owned(),
            },
            Mend::AddProvider,
        )),
    }
}

fn joined(roles: &BTreeSet<String>) -> String {
    roles
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use crate::providers::Settings;
    use salsa_ipc::keys::Precondition;

    use super::*;

    /// A public key: off the curve, which the store doesn't mind.
    fn jwk() -> crate::ticket::Jwk {
        let point = [&[4][..], &[7; 32], &[8; 32]].concat();
        crate::ticket::Jwk::from_point(&point).unwrap()
    }

    fn set(roles: &[&str]) -> BTreeSet<String> {
        roles.iter().map(|r| (*r).to_owned()).collect()
    }

    fn provider(name: &str, roles: &[&str], keyed: bool) -> Provider {
        Provider {
            name: name.into(),
            settings: Settings {
                kind: "anthropic".into(),
                model: "m".into(),
                base_url: "https://llm.example.com".into(),
                roles: roles.iter().map(|r| (*r).to_owned()).collect(),
                run_tokens: 1000,
                ca_certificates: String::new(),
            },
            key_updated_at: i64::from(keyed),
            updated_at: 1,
        }
    }

    /// Each thing that can be missing names its own cause and its own mend.
    #[test]
    fn a_role_s_and_a_provider_s_gaps_name_their_own_cause() {
        let role = |has: &[&str], admits: &[&str]| {
            shared("ci", &set(has), "desk-1", &set(admits), Mend::TargetRoles)
        };
        assert_eq!(
            role(&["ops"], &["desks", "ops"]).unwrap(),
            "ops, which desk-1 admits"
        );
        let (why, mend) = role(&["ops"], &["desks"]).unwrap_err();
        assert!(
            why.starts_with("ci has ops, and desk-1 admits desks."),
            "{why}"
        );
        assert_eq!(mend, Mend::Grant("desks".into()));
        let (why, _) = role(&[], &["desks"]).unwrap_err();
        assert!(why.starts_with("ci has no role,"), "{why}");
        let (why, mend) = role(&["ops"], &[]).unwrap_err();
        assert!(why.contains("admits no role, so nobody"), "{why}");
        assert_eq!(mend, Mend::TargetRoles);

        let task = |providers: &[Provider], wanted: Option<&str>| {
            for_tasks("ci", &set(&["ops"]), providers, wanted)
        };
        let claude = provider("claude", &["ops"], true);
        let theirs = provider("theirs", &["hr"], true);
        let nobody = provider("nobody", &[], true);
        let (why, mend) = task(&[], None).unwrap_err();
        assert!(why.starts_with("no LLM provider is set up"), "{why}");
        assert_eq!(mend, Mend::AddProvider);
        assert!(
            task(&[claude.clone(), theirs.clone()], None)
                .unwrap()
                .starts_with("claude,")
        );
        let (_, mend) = task(&[nobody.clone(), theirs.clone()], None).unwrap_err();
        assert_eq!(mend, Mend::Grant("hr".into()));
        let (_, mend) = task(&[nobody], None).unwrap_err();
        assert_eq!(mend, Mend::ProviderRoles("nobody".into()));
        let (why, _) = task(&[claude.clone(), theirs], Some("theirs")).unwrap_err();
        assert!(why.contains("theirs admits hr"), "{why}");
        let (why, _) = task(&[claude], Some("gpt")).unwrap_err();
        assert_eq!(why, "no LLM provider is named gpt");
        let (why, mend) = task(&[provider("claude", &["ops"], false)], None).unwrap_err();
        assert_eq!(why, "claude has no API key");
        assert_eq!(mend, Mend::ProviderKey("claude".into()));
    }

    /// A role of the target's folder, or of one above it, lets a principal use it, as it does
    /// where the server decides.
    #[test]
    fn a_folder_s_role_counts() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let key = jwk();
        store.add_principal("ci", &key, &["ops".into()], 1).unwrap();
        let entry = crate::inventory::TargetInput {
            host: Some("192.0.2.1".into()),
            port: Some(22),
            user: "alice".into(),
            host_key_sha256: Some("SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into()),
            ..crate::inventory::TargetInput::empty("desk-1")
        }
        .check()
        .unwrap();
        store.add_target(&entry, false, 1).unwrap();
        let said = |store: &Store, name: &str, target: &str| -> Vec<(&'static str, String, bool)> {
            of(store, name, target, None)
                .unwrap()
                .into_iter()
                .map(|n| (n.what, n.text, n.mend.is_none()))
                .collect()
        };
        let before = said(&store, "ci", "desk-1");
        assert!(before[2].1.contains("admits no role"), "{before:?}");
        store
            .put_group_if("lab", &["ops".into()], &Precondition::Absent, "dev", 1)
            .unwrap();
        store
            .set_target_group("desk-1", Some("lab/desks"), "dev", 1)
            .unwrap();
        let after = said(&store, "ci", "desk-1");
        assert_eq!(
            after[2],
            ("role", "ops, which desk-1 admits".to_owned(), true)
        );
        assert!(!after[3].2, "{after:?}");
        let none = said(&store, "cd", "desk-2");
        assert_eq!(none[0].1, "no service principal is named cd");
        assert_eq!(none[1].1, "no target is named desk-2");
        assert_eq!(none.len(), 3, "{none:?}");
    }
}
