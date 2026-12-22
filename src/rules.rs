// SPDX-License-Identifier: GPL-2.0-or-later
//! Who says yes to what. A line of rules is `ACTION WHO`: Settings hold some for every project, and a
//! project's `.pingpong-rules` its own. A project's can only make a step wait for more than it would,
//! never for less: an agent can write in its project. With no rules at all everything is as the list
//! of steps (approve.rs) has it.
//!
//! What waits is asked about by approve.rs, before the tool runs.

use crate::approve;
use std::fmt;

/// The file at a project's top (or in any folder of it) that holds its rules.
pub const FILE: &str = ".pingpong-rules";

/// What a rule can be about, and what that is.
pub const ACTIONS: [(&str, &str); 8] = [
    ("merge", "pingpong merged"),
    ("push", "git push"),
    ("release", "a tag pushed, gh or glab release"),
    ("install", "installing packages"),
    ("migration", "writing a file the rule names"),
    ("others-files", "writing a file another agent changed for an open task, or has claimed"),
    ("delete-outside", "rm outside the agent's folder"),
    ("root", "pingpong root"),
];

/// Whose yes it takes, from the least to the most.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Who {
    Anyone,
    Lead,
    Person,
    Nobody,
}

impl Who {
    fn read(word: &str) -> Option<Who> {
        [Who::Anyone, Who::Lead, Who::Person, Who::Nobody].into_iter().find(|w| w.to_string() == word)
    }
}

impl fmt::Display for Who {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Who::Anyone => "anyone",
            Who::Lead => "lead",
            Who::Person => "person",
            Who::Nobody => "nobody",
        })
    }
}

/// `ACTION WHO [PATH...]` or `ACTION@AGENT WHO [PATH...]`.
#[derive(Clone, Debug, PartialEq)]
struct Rule {
    action: String,
    agent: String,
    who: Who,
    paths: Vec<String>,
    line: usize,
}

/// The rules in a text, and the lines that aren't one, each with why.
fn read(text: &str) -> (Vec<Rule>, Vec<String>) {
    let (mut rules, mut wrong) = (Vec::new(), Vec::new());
    for (i, l) in text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty() && !l.trim().starts_with('#')) {
        let mut w = l.split_whitespace();
        let (action, agent) = w.next().map(|a| a.split_once('@').unwrap_or((a, ""))).unwrap_or_default();
        let (said, paths) = (w.next().unwrap_or(""), w.map(str::to_string).collect::<Vec<_>>());
        let who = Who::read(said);
        let why = if !ACTIONS.iter().any(|(a, _)| *a == action) {
            "no such action"
        } else if action == "root" && who == Some(Who::Anyone) {
            "a root command always takes a yes"
        } else if (action == "migration") == paths.is_empty() {
            if action == "migration" { "it takes the paths it's about" } else { "only migration takes paths" }
        } else if who.is_none() {
            // (a slip in the last word doesn't open what was to be closed)
            "not one of anyone, lead, person, nobody: taken as person"
        } else {
            ""
        };
        if !why.is_empty() {
            wrong.push(format!("line {}: {}: {why}", i + 1, l.trim()));
        }
        if why.is_empty() || why.ends_with("person") {
            rules.push(Rule { action: action.into(), agent: agent.to_lowercase(), who: who.unwrap_or(Who::Person), paths, line: i + 1 });
        }
    }
    (rules, wrong)
}

/// The rules that apply in some folders.
#[derive(Debug, Default)]
pub struct Rules {
    settings: Vec<Rule>,
    /// A project's folder, and its file's.
    projects: Vec<(String, Vec<Rule>)>,
    wrong: Vec<String>,
}

/// Whose yes an action takes, and by which rule.
#[derive(Clone, Debug, PartialEq)]
pub struct Verdict {
    pub who: Who,
    pub why: String,
}

impl Rules {
    fn new(settings: &str, projects: Vec<(String, String)>) -> Rules {
        let (own, wrong) = read(settings);
        let mut all = Rules { settings: own, wrong: wrong.into_iter().map(|w| format!("Settings, {w}")).collect(), ..Rules::default() };
        for (dir, text) in projects {
            let (rules, wrong) = read(&text);
            all.wrong.extend(wrong.into_iter().map(|w| format!("{dir}/{FILE}, {w}")));
            all.projects.push((dir, rules));
        }
        all
    }

    /// The rules in Settings, and those of the projects these files or folders are in.
    pub fn of(places: &[&str]) -> Rules {
        let mut found: Vec<(String, String)> = Vec::new();
        for one in places.iter().flat_map(|p| crate::claims_files::above(&format!("{}/x", p.trim_end_matches('/')), FILE)) {
            if !found.contains(&one) {
                found.push(one);
            }
        }
        Rules::new(&crate::config::Config::load().settings.rules, found)
    }

    fn none(&self) -> bool {
        self.settings.is_empty() && self.projects.is_empty()
    }

    /// Whose yes `action` takes from this agent; None: no rule says. `path`: the file it's about.
    /// `usual`: whose it takes without a rule: a project's rule that asks for no more than that, or
    /// than the Settings' rule, changes nothing.
    fn on(&self, action: &str, agent: &str, path: &str, usual: Who) -> Option<Verdict> {
        let last = |rules: &[Rule], inside: &str, from: &str| {
            let fits = |r: &&Rule| r.action == action && (r.agent.is_empty() || r.agent == agent) && (r.paths.is_empty() || r.paths.iter().any(|p| crate::claims_files::names(p, inside)));
            rules.iter().rev().find(fits).map(|r| Verdict { who: r.who, why: format!("{from} line {}", r.line) })
        };
        let mut out = last(&self.settings, path.trim_start_matches('/'), "Settings,");
        for (dir, rules) in &self.projects {
            let inside = path.strip_prefix(dir.as_str()).unwrap_or(path).trim_start_matches('/');
            if let Some(v) = last(rules, inside, &format!("{dir}/{FILE}")).filter(|v| v.who > out.as_ref().map_or(usual, |o| o.who)) {
                out = Some(v);
            }
        }
        out
    }

    /// Whose yes a root command takes; None: as Settings > This machine has it.
    pub fn root(&self, agent: &str) -> Option<Verdict> {
        self.on("root", agent, "", Who::Lead)
    }
}

/// What the commands of an action look like, as the list of steps would have them.
fn commands(action: &str) -> String {
    let listed = |of: &[&str]| approve::DEFAULT_LIST.lines().filter(|l| l.split_whitespace().next().is_some_and(|p| of.contains(&p))).collect::<Vec<_>>().join("\n");
    match action {
        "merge" => "pingpong merged\npp merged".into(),
        "push" => "git push".into(),
        // (a tag's name looks like a branch's: v and a digit is taken for a tag)
        "release" => {
            let tags = |at: &str| (0..10).map(|n| format!("git push {at}v{n}*\n")).collect::<String>();
            format!("gh release create\ngh release edit\ngh release upload\ngh release delete\nglab release create\nglab release upload\nglab release delete\ngit push --tags\ngit push --follow-tags\ngit push --mirror\ngit push * tag\ngit push * refs/tags/*\n{}{}", tags("* "), tags("* * "))
        }
        "install" => listed(&["pacman", "apt", "apt-get", "dnf", "pip", "pip3", "npm", "cargo", "winget", "choco"]),
        "delete-outside" => "rm OUTSIDE".into(),
        _ => String::new(),
    }
}

/// Where a command runs: its folder, and what's needed to read it (see approve::needs_yes).
pub struct At<'a> {
    pub folder: &'a str,
    pub cwd: &'a str,
    pub home: &'a str,
}

/// Whose yes a shell command takes; None: it goes ahead. `list`: the steps in Settings.
pub fn on_command(rules: &Rules, agent: &str, command: &str, list: &str, at: &At) -> Option<Verdict> {
    let met = |list: &str| approve::needs_yes(command, list, at.folder, at.cwd, at.home);
    if rules.none() {
        return met(list).map(|why| Verdict { who: Who::Person, why });
    }
    let flat = |l: &str| l.split_whitespace().collect::<Vec<_>>().join(" ");
    let kinds = ["merge", "push", "release", "install", "delete-outside"].map(|a| (a, commands(a)));
    let is_of = |line: &str, kind: &str| kind.lines().any(|k| k == flat(line));
    // (a listed step that no action covers is the person's, whatever the rules say)
    let rest: String = list.lines().filter(|l| !kinds.iter().any(|(_, k)| is_of(l, k))).map(|l| format!("{l}\n")).collect();
    let mut all: Vec<Verdict> = met(&rest).map(|why| Verdict { who: Who::Person, why }).into_iter().collect();
    for (action, kind) in &kinds {
        let own: String = list.lines().filter(|l| is_of(l, kind)).map(|l| format!("{l}\n")).collect();
        let listed = met(&own);
        let usual = if listed.is_some() { Who::Person } else { Who::Anyone };
        let Some(shown) = listed.or_else(|| met(kind)) else { continue };
        all.push(match rules.on(action, agent, "", usual) {
            Some(v) => Verdict { who: v.who, why: format!("{action}, by {}", v.why) },
            None => Verdict { who: usual, why: shown },
        });
    }
    strictest(all)
}

/// Whose yes writing a file takes; None: anyone may. `owned`: the file is another's
/// (.pingpong-owners); `others`: asked only when a rule is about it: who else is on the file.
pub fn on_file(rules: &Rules, agent: &str, path: &str, owned: Option<String>, others: impl Fn() -> Option<String>) -> Option<Verdict> {
    let mut all: Vec<Verdict> = owned.map(|why| Verdict { who: Who::Person, why }).into_iter().collect();
    if path.rsplit(['/', '\\']).next() == Some(FILE) {
        all.push(Verdict { who: Who::Person, why: "the project's rules".into() });
    }
    all.extend(rules.on("migration", agent, path, Who::Anyone).map(|v| Verdict { who: v.who, why: format!("migration, by {}", v.why) }));
    if let Some(v) = rules.on("others-files", agent, path, Who::Anyone).filter(|v| v.who > Who::Anyone) {
        all.extend(others().map(|who| Verdict { who: v.who, why: format!("others-files, by {}: {who}", v.why) }));
    }
    strictest(all)
}

fn strictest(all: Vec<Verdict>) -> Option<Verdict> {
    // (of equals the first)
    all.into_iter().rev().max_by_key(|v| v.who).filter(|v| v.who > Who::Anyone)
}

/// `pingpong rules`: each action, whose yes it takes and why.
pub fn shown(rules: &Rules, agent: &str, list: &str) -> String {
    let mut out = String::new();
    let mut row = |action: &str, who: &str, why: &str| out.push_str(&format!("{action:<15} {who:<8} {why}\n"));
    for (action, what) in ACTIONS {
        if action == "migration" {
            let all = rules.settings.iter().map(|r| (r, "Settings,".to_string())).chain(rules.projects.iter().flat_map(|(d, rs)| rs.iter().map(move |r| (r, format!("{d}/{FILE}")))));
            let mut any = false;
            for (r, from) in all.filter(|(r, _)| r.action == action && (r.agent.is_empty() || r.agent == agent)) {
                any = true;
                row(action, &r.who.to_string(), &format!("{}  ({from} line {})", r.paths.join(" "), r.line));
            }
            if !any {
                row(action, "anyone", "no rule names any paths");
            }
            continue;
        }
        let kind = commands(action);
        let steps: Vec<&str> = list.lines().map(str::trim).filter(|l| kind.lines().any(|k| k == l.split_whitespace().collect::<Vec<_>>().join(" "))).collect();
        let usual = if action == "root" { Who::Lead } else if steps.is_empty() { Who::Anyone } else { Who::Person };
        match rules.on(action, agent, "", usual) {
            Some(v) => row(action, &v.who.to_string(), &format!("{what}  ({})", v.why)),
            None if action == "root" => row(action, "person", &format!("{what}  (or the lead, once the wait in Settings is over)")),
            None if steps.is_empty() => row(action, "anyone", &format!("{what}  (no rule, and not in the list of steps)")),
            None => row(action, "person", &format!("{what}  (the list of steps in Settings)")),
        }
    }
    out.push_str("Any other step in Settings' list waits for the person. A project's rules can only ask for more than Settings do, never for less.\nThe lead answers only for agents on its own machine: on another, what is left to the lead waits for the person.\n");
    if !rules.wrong.is_empty() {
        out.push_str(&format!("not understood:\n{}", rules.wrong.iter().map(|w| format!("  {w}\n")).collect::<String>()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(settings: &str, project: &str) -> Rules {
        Rules::new(settings, if project.is_empty() { vec![] } else { vec![("/w/proj".into(), project.into())] })
    }

    fn who(r: &Rules, agent: &str, command: &str) -> Who {
        on_command(r, agent, command, approve::DEFAULT_LIST, &At { folder: "/w/proj", cwd: "/w/proj", home: "/w" }).map_or(Who::Anyone, |v| v.who)
    }

    #[test]
    fn without_rules_the_list_of_steps_decides() {
        for (command, whose) in [("git push", Who::Person), ("cargo install x", Who::Person), ("rm /etc/x", Who::Person), ("dd if=a of=b", Who::Person), ("pingpong merged x", Who::Anyone), ("gh release create v1", Who::Anyone), ("ls", Who::Anyone)] {
            // (a rule about something else changes nothing either)
            for r in [rules("", ""), rules("", "migration person db/")] {
                assert_eq!(who(&r, "sam", command), whose, "{command}");
            }
        }
        assert_eq!(on_command(&rules("", ""), "sam", "git push", "", &At { folder: "/w", cwd: "/w", home: "" }), None, "taken off the list");
    }

    #[test]
    fn each_action_by_each_who() {
        for (action, command) in [
            ("merge", "pingpong merged page"),
            ("merge", "pp --from sam merged page"),
            ("push", "cd x && git push origin main"),
            ("release", "gh release create v1.0"),
            ("release", "git push origin v1.0"),
            ("release", "git push --tags"),
            ("install", "sudo pacman -S jq"),
            ("install", "npm i -g x"),
            ("delete-outside", "rm -rf ../other"),
        ] {
            let listed = who(&rules("", ""), "sam", command);
            for whose in [Who::Anyone, Who::Lead, Who::Person, Who::Nobody] {
                let line = format!("{action} {whose}\n");
                // (a tag's push is a push too: that one stays the person's)
                let least = if action == "release" { listed } else { Who::Anyone };
                assert_eq!(who(&rules(&line, ""), "sam", command), whose.max(least), "Settings: {line}{command}");
                assert_eq!(who(&rules("", &line), "sam", command), whose.max(listed), "a project asks for more, never for less: {line}{command}");
            }
        }
        assert_eq!(who(&rules("release nobody", ""), "sam", "git push origin main"), Who::Person, "no tag");
        assert_eq!(who(&rules("merge nobody", ""), "sam", "pingpong ready page"), Who::Anyone);
    }

    #[test]
    fn a_let_through_step_doesnt_take_another_with_it() {
        let r = rules("push anyone\ninstall anyone", "");
        assert_eq!(who(&r, "sam", "git push"), Who::Anyone);
        assert_eq!(who(&r, "sam", "git push && rm -rf /w/other"), Who::Person);
        assert_eq!(who(&r, "sam", "git push && git reset --hard"), Who::Person);
        let own = format!("{}cargo publish\n", approve::DEFAULT_LIST);
        assert_eq!(on_command(&r, "sam", "cargo publish", &own, &At { folder: "/w", cwd: "/w", home: "" }).unwrap().who, Who::Person, "a step the person added stays theirs");
    }

    #[test]
    fn an_agents_own_line_and_the_last_that_fits() {
        let r = rules("push lead\npush@sam anyone", "push@robin nobody");
        assert_eq!([who(&r, "sam", "git push"), who(&r, "robin", "git push"), who(&r, "wren", "git push")], [Who::Anyone, Who::Nobody, Who::Lead]);
    }

    #[test]
    fn files_that_wait() {
        let r = rules("", "migration lead db/migrations *.sql\nmigration person db/migrations/live\nothers-files person");
        let on = |path: &str, owned: Option<&str>, other: Option<&str>| on_file(&r, "sam", path, owned.map(str::to_string), || other.map(str::to_string)).map(|v| v.who);
        assert_eq!(on("/w/proj/db/migrations/1.rs", None, None), Some(Who::Lead));
        assert_eq!(on("/w/proj/db/migrations/live/1.rs", None, None), Some(Who::Person));
        assert_eq!(on("/w/proj/a/b/x.sql", None, None), Some(Who::Lead));
        assert_eq!(on("/w/proj/src/x.rs", None, None), None);
        assert_eq!(on("/w/proj/src/x.rs", None, Some("robin changed it")), Some(Who::Person));
        assert_eq!(on("/w/proj/db/migrations/1.rs", Some("robin's file"), None), Some(Who::Person), "the strictest");
        assert_eq!(on("/w/proj/.pingpong-rules", None, None), Some(Who::Person), "the rules themselves");
        let none = rules("", "");
        assert_eq!(on_file(&none, "sam", "/w/proj/x.rs", None, || panic!("asked for nothing")), None);
    }

    #[test]
    fn root_is_never_anyones() {
        let root = |s: &str, p: &str| rules(s, p).root("sam").map(|v| v.who);
        assert_eq!([root("", ""), root("root lead", ""), root("root anyone", ""), root("root person", "root lead")], [None, Some(Who::Lead), None, Some(Who::Person)]);
        assert_eq!([root("", "root lead"), root("root lead", "root person"), root("", "root nobody")], [None, Some(Who::Person), Some(Who::Nobody)]);
    }

    #[test]
    fn a_line_that_isnt_a_rule_is_said_and_opens_nothing() {
        let r = rules("push persn\nfly anyone\nmigration person\npush@sam lead x/", "");
        assert_eq!(who(&r, "sam", "git push"), Who::Person);
        assert_eq!(r.wrong.len(), 4, "{:?}", r.wrong);
        assert_eq!(who(&rules("", "merge persn"), "sam", "pingpong merged x"), Who::Person);
        let text = shown(&rules("push lead", "merge person\nmigration lead db/"), "", approve::DEFAULT_LIST);
        for part in ["push            lead     git push  (Settings, line 1)", "merge           person   pingpong merged  (/w/proj/.pingpong-rules line 1)", "migration       lead     db/", "root            person", "install         person", "never for less", "on its own machine"] {
            assert!(text.contains(part), "{part}\n{text}");
        }
    }
}
