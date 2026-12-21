use super::Session;
use hub_core::{planner, Error, HostPaths};
use serde_json::json;

pub fn run(paths: &HostPaths, as_json: bool) -> Result<u8, Error> {
    let mut store = super::open_store(paths, false)?;
    let mut reports = vec![];
    let plans = Session::plans(paths, &mut store, &Default::default())?;
    let enabled = plans.iter().map(|(s, _)| s.adapter.id()).collect();
    let skills = hub_adapters::skills::plan(paths, &store.ledger.skills, &enabled)?;
    let mut all_clean = skills.after == store.ledger.skills;
    if !as_json {
        for line in skills.notices.iter().chain(&skills.diff) {
            println!("{line}")
        }
        for (id, links) in &store.ledger.skills.links {
            for name in links.keys() {
                println!("Managed {} skill {name}", id.name())
            }
        }
    }
    for (session, plan) in plans {
        let name = match session.adapter.id() {
            hub_adapters::HarnessId::Claude => "Claude Code",
            hub_adapters::HarnessId::Antigravity => "Antigravity",
            _ => session.adapter.binary(),
        };
        let names = planner::DisplayNames::new(&session.entries, &plan.patch, &plan.collisions);
        let collisions: Vec<_> = plan.collisions.iter().map(|c| names.collision(c)).collect();
        let drift: std::collections::BTreeMap<_, _> = session
            .ownership
            .drift(
                &session.entries,
                session.adapter.capabilities().app_mutable_subfields,
            )
            .into_iter()
            .map(|(id, kind)| (names.get(&id), kind))
            .collect();
        let clean =
            !session.rewrite && drift.is_empty() && !plan.changed() && plan.collisions.is_empty();
        all_clean &= clean;
        let diff = if plan.collisions.is_empty() {
            session.adapter.diff(&session.entries, &plan.patch)?
        } else {
            String::new()
        };
        if as_json {
            reports.push(json!({
                "notices":session.notices, "rewrite_required":session.rewrite,
                "harness":session.adapter.id(),"clean":clean,
                "managed":session.ownership.keys.keys().map(|s|names.get(s)).collect::<Vec<_>>(),
                "drift":drift,"collisions":collisions,
                "FIRST_SYNC_COLLISION":collisions.iter().map(|c| c.live).collect::<Vec<_>>(),
                "preview":names.preview(&session.entries),"diff":diff,
                "unsafe_for_backup":plan.unsafe_for_backup(),
            }));
        } else {
            for notice in &session.notices {
                println!("{notice}");
            }
            println!(
                "{name} — {}",
                if clean { "clean" } else { "pending changes" }
            );
            for key in session.ownership.keys.keys() {
                println!("Managed {}", names.get(key));
            }
            for (id, kind) in drift {
                println!("{} {}", id, json!(kind).as_str().unwrap());
                if kind == hub_core::state::Drift::RemovedByHarnessApp {
                    println!("Close or reload {name}, then run agenthub sync.");
                }
            }
            for collision in collisions {
                println!("{}: {collision}", session.adapter.id().name());
            }
            print!("{diff}");
            if plan.unsafe_for_backup() {
                println!("{}", Error::UnsafeJournal);
            }
        }
    }
    if as_json {
        let mut report = match reports.len() {
            0 => json!({"enabled":false,"clean":true}),
            1 => reports.pop().unwrap(),
            _ => json!({"clean":all_clean,"harnesses":reports}),
        };
        if !skills.after.empty() || !store.ledger.skills.empty() || !skills.notices.is_empty() {
            report["clean"] = json!(all_clean);
            let managed: std::collections::BTreeMap<_, _> = store
                .ledger
                .skills
                .links
                .iter()
                .map(|(id, m)| (id.name(), m.keys().collect::<Vec<_>>()))
                .collect();
            report["skills"] = json!({"managed":managed,"notices":skills.notices,"diff":skills.diff,"clean":skills.after==store.ledger.skills});
        }
        println!("{report}");
    }
    Ok(if all_clean { 0 } else { 2 })
}
