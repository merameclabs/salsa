//! `salsa principal check`'s lines: what [`salsa_control::needs`] found, each missing thing with the
//! app's page and the command that mends it. The app shows the same, with a button for each.

use anyhow::Result;
use salsa_control::needs::{self, Mend};
use salsa_control::store::Store;

/// A line for each thing `name` needs to work on `target`, and whether it has all of it. A command
/// named in a line ends with `state`, the options that chose this store.
pub fn report(
    store: &Store,
    name: &str,
    target: &str,
    provider: Option<&str>,
    state: &str,
) -> Result<(String, bool)> {
    let needs = needs::of(store, name, target, provider)?;
    // What a new target or provider would be given: a role it has already.
    let role = store
        .principal_named(name)?
        .and_then(|p| p.roles.first().cloned())
        .unwrap_or_else(|| "ROLE".to_owned());
    let met = needs.iter().all(|n| n.mend.is_none());
    let mut out = String::new();
    for need in needs {
        let word = if need.mend.is_none() { "ok" } else { "missing" };
        let how = need.mend.map_or_else(String::new, |mend| {
            how(&mend, name, target, provider, &role, state)
        });
        out.push_str(&format!(
            "{:<9}  {word:<7}  {}{how}\n",
            need.what, need.text
        ));
    }
    Ok((out, met))
}

/// What follows the cause in a line: where the app mends it, and the command.
fn how(
    mend: &Mend,
    name: &str,
    target: &str,
    provider: Option<&str>,
    role: &str,
    state: &str,
) -> String {
    match mend {
        Mend::AddPrincipal => format!(
            ". In the app: Agents, Add a service principal. Here: salsa principal keygen {name}.pem \
             >{name}.jwk, then salsa principal add {name} --jwk {name}.jwk{state}"
        ),
        Mend::AddTarget => format!(
            ". In the app: Connections, Add a connection. Here: salsa target add {target} (--help \
             has its options), with --role {role}{state}"
        ),
        Mend::Grant(role) => format!(": salsa principal grant {name} {role}{state}"),
        Mend::TargetRoles => {
            format!(". Give it one in the app: Connections, {target}, its roles")
        }
        Mend::AddProvider => format!(
            ". In the app: Agents, Model providers. Here, with its API key on stdin: salsa provider \
             set {} --kind KIND --model MODEL --role {role}{state}",
            provider.unwrap_or("NAME")
        ),
        Mend::ProviderKey(p) => format!(". In the app: Agents, Model providers, {p}"),
        Mend::ProviderRoles(p) => {
            format!(". Give it one in the app: Agents, Model providers, {p}, its roles")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each mend ends the line with what to do, and a command with the options that chose the store.
    #[test]
    fn a_mend_is_a_page_and_a_command() {
        let said = |mend: Mend| how(&mend, "ci", "desk-1", None, "ops", " --state-dir S");
        assert_eq!(
            said(Mend::Grant("desks".into())),
            ": salsa principal grant ci desks --state-dir S"
        );
        assert!(said(Mend::AddTarget).ends_with("with --role ops --state-dir S"));
        assert!(said(Mend::AddProvider).contains("salsa provider set NAME --kind"));
        assert!(said(Mend::AddPrincipal).contains("salsa principal add ci --jwk ci.jwk"));
        assert!(said(Mend::TargetRoles).ends_with("Connections, desk-1, its roles"));
    }
}
