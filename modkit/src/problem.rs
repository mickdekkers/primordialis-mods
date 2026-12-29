//! What the log says when the mod can't run, or not fully: in plain words what happened and what to
//! do about it, for the player, and then what a developer needs to fix it. Each report is one log
//! entry that has everything, so that it's enough to paste only that.
//!
//! Advice must be safe to follow for someone who follows it blindly: it never risks saves, found
//! cells or settings, never weakens the PC's protection, and links to nothing but the mod's homepage.
//! And it must be true: a report only says the game is unchanged when it is.

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use crate::environment::Loader;
use crate::game::bindings::Unavailable;
use crate::log;

/// Why the mod can't run: what the log explains to the player.
#[derive(Debug)]
pub(crate) struct Problem {
    pub kind: ProblemKind,
    /// The technical findings, one per entry, for a developer. One can have several lines.
    pub details: Vec<String>,
}

impl Problem {
    pub fn new(kind: ProblemKind, detail: impl Into<String>) -> Self {
        Problem {
            kind,
            details: vec![detail.into()],
        }
    }
}

/// An error nothing more is known about.
impl From<String> for Problem {
    fn from(error: String) -> Self {
        Problem::new(ProblemKind::Unexpected, error)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProblemKind {
    /// The game's symbols were found, but the game isn't what the mod expects.
    GameChanged,
    /// The game folder has no `pdbs.zip`.
    SymbolsMissing,
    /// `pdbs.zip`, or the PDB in it, can't be read.
    SymbolsUnreadable,
    /// `pdbs.zip` belongs to another version of the game than the running executable.
    SymbolsMismatched,
    /// The symbols can't be written to the mod's cache in the game folder.
    CannotWrite,
    /// The game's functions can't be hooked.
    HookingFailed,
    /// Another copy of the mod, or another modkit mod, already hooked the game.
    AlreadyRunning,
    /// Anything else, including panics: most likely a bug in the mod.
    Unexpected,
}

/// Has Steam repair the game's files.
const VERIFY_GAME_FILES: &str = "\
Have Steam check the game's files, which puts back missing and damaged ones: close the game,
then in Steam, right-click Primordialis and choose Properties > Installed Files > Verify
integrity of game files. Your saves are safe: they aren't in the game folder, but in
%APPDATA%\\Primordialis. Game files you changed yourself (such as scripts in the `data` folder)
are put back to the originals, though, so copy those somewhere else first.";
const START_AGAIN: &str = "Start the game again.";

impl ProblemKind {
    /// Names the kind in the log, so that reports can be searched. Never change one.
    fn code(self) -> &'static str {
        match self {
            ProblemKind::GameChanged => "game-changed",
            ProblemKind::SymbolsMissing => "symbols-missing",
            ProblemKind::SymbolsUnreadable => "symbols-unreadable",
            ProblemKind::SymbolsMismatched => "symbols-mismatched",
            ProblemKind::CannotWrite => "cannot-write",
            ProblemKind::HookingFailed => "hooking-failed",
            ProblemKind::AlreadyRunning => "already-running",
            ProblemKind::Unexpected => "unexpected",
        }
    }

    /// Completes "the mod is off: ".
    fn headline(self) -> &'static str {
        match self {
            ProblemKind::GameChanged => "it doesn't support this version of the game",
            ProblemKind::SymbolsMissing => "the game's file pdbs.zip is missing",
            ProblemKind::SymbolsUnreadable => "the game's file pdbs.zip can't be read",
            ProblemKind::SymbolsMismatched => {
                "the game's file pdbs.zip is from another version of the game"
            }
            ProblemKind::CannotWrite => "it can't write its files in the game folder",
            ProblemKind::HookingFailed => "it couldn't connect to the game",
            ProblemKind::AlreadyRunning => "another copy of it is already running",
            ProblemKind::Unexpected => "it ran into an unexpected problem",
        }
    }

    fn explanation(self) -> &'static str {
        match self {
            ProblemKind::GameChanged => {
                "\
The mod looks up what it uses in the game each time the game starts, and this time some of it
isn't what this version of the mod expects. Most likely a game update changed it."
            }
            ProblemKind::SymbolsMissing => {
                "\
The mod finds its way around the game with pdbs.zip, a file that comes with the game. It isn't
in the game folder."
            }
            ProblemKind::SymbolsUnreadable => {
                "\
The mod finds its way around the game with pdbs.zip, a file that comes with the game. It can't
be read: it may be damaged, or in use by another program."
            }
            ProblemKind::SymbolsMismatched => {
                "\
The mod finds its way around the game with pdbs.zip, a file that comes with the game. The one in
the game folder doesn't belong to the version of the game that's running: a game update may not
have finished, or one of the two files was replaced."
            }
            ProblemKind::CannotWrite => {
                "\
The mod unpacks a file of about 10 MB into its cache folder in the game folder, and Windows
didn't let it. The drive may be full, or another program may be using or protecting the folder."
            }
            ProblemKind::HookingFailed => {
                "\
The mod works by hooking a few of the game's functions, and that failed. Another mod or program
that changes the game while it runs may be in the way."
            }
            ProblemKind::AlreadyRunning => {
                "\
The game loaded the mod twice (or loaded another mod made with the same framework). The copy
that came first is running, so this one turned itself off."
            }
            ProblemKind::Unexpected => "This is most likely a bug in the mod.",
        }
    }

    /// What the player can try, before looking for a newer version and reporting the problem.
    fn fixes(self) -> &'static [&'static str] {
        match self {
            ProblemKind::GameChanged => &[],
            ProblemKind::SymbolsMissing
            | ProblemKind::SymbolsUnreadable
            | ProblemKind::SymbolsMismatched => &[VERIFY_GAME_FILES, START_AGAIN],
            ProblemKind::CannotWrite => &[
                "Check that the drive the game is on has some free space.",
                "\
Restart your PC, in case another program keeps a file in use, and start the game again. If
Windows or your antivirus shows that it blocked the game from changing a file, mention that
when you report the problem.",
            ],
            ProblemKind::HookingFailed => &[
                "Close the game and start it again: it may have been a one-time problem.",
                "\
If you use other mods, or programs that change or draw over the game, start the game once
without them, to see whether one of them is in the way. If so, mention it when you report
the problem.",
            ],
            ProblemKind::AlreadyRunning => &[
                "If the mod works in the game, you don't have to do anything.",
                "\
To load it only once, close the game and look for a second copy of the mod, for example in
another folder inside the `mods` folder of your mod loader. Keep the newest one, and move the
other out of there, to a folder where it isn't loaded.",
            ],
            ProblemKind::Unexpected => {
                &["Close the game and start it again: it may have been a one-time problem."]
            }
        }
    }
}

/// What the mod was doing while it started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Starting,
    LoadingSettings,
    LoadingSymbols,
    MatchingGame,
    Hooking,
}

impl Step {
    /// Completes "failed while ".
    fn describe(self) -> &'static str {
        match self {
            Step::Starting => "starting",
            Step::LoadingSettings => "loading the settings",
            Step::LoadingSymbols => "loading the game's symbols",
            Step::MatchingGame => "looking up the game's functions and data in its symbols",
            Step::Hooking => "hooking the game's functions",
        }
    }
}

/// What reports say about the mod and the PC it runs on.
#[derive(Clone, Debug)]
pub(crate) struct Context {
    pub title: &'static str,
    pub version: &'static str,
    pub homepage: &'static str,
    pub loader: Loader,
    /// See `environment::describe`.
    pub environment: Vec<String>,
}

static CONTEXT: Mutex<Option<Arc<Context>>> = Mutex::new(None);

pub(crate) fn set_context(context: Context) {
    *CONTEXT.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(context));
}

/// Adds a line to the environment in later reports, found out after `set_context`.
pub(crate) fn add_to_environment(line: String) {
    let mut context = CONTEXT.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(context) = context.as_mut() {
        Arc::make_mut(context).environment.push(line);
    }
}

fn context() -> Option<Arc<Context>> {
    CONTEXT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// Logs why the mod isn't running. `step` is what it was doing.
pub(crate) fn report(problem: &Problem, step: Step) {
    match context() {
        Some(context) => log::error(&render(problem, step, &context, log::path().as_deref())),
        None => log::error(&format!("not active: {}", problem.details.join("; "))),
    }
}

/// Logs which parts of the mod are left out, while the rest runs.
pub(crate) fn report_unavailable(unavailable: &[Unavailable]) {
    if unavailable.is_empty() {
        return;
    }
    if let Some(context) = context() {
        let log = log::path();
        log::warn(&render_unavailable(unavailable, &context, log.as_deref()));
    }
}

/// Logs that the feature named `feature` is off because it panicked, with `details` for a developer.
pub(crate) fn report_feature_off(feature: &str, details: Vec<String>) {
    match context() {
        Some(context) => log::error(&render_feature_off(
            feature,
            details,
            &context,
            log::path().as_deref(),
        )),
        None => log::error(&format!("{feature} is off: {}", details.join("; "))),
    }
}

fn render(problem: &Problem, step: Step, context: &Context, log: Option<&Path>) -> String {
    let kind = problem.kind;
    let mut happened = vec![kind.explanation().to_owned()];
    happened.push(aftermath(kind, step, context.loader));
    happened.push("The mod never writes to your saves.".to_owned());
    let mut details = vec![format!("failed while {}:", step.describe())];
    details.extend(problem.details.iter().map(|detail| bullet("- ", detail)));
    let Context { title, version, .. } = context;
    Report {
        headline: format!("{title} {version} is off: {}", kind.headline()),
        code: kind.code(),
        happened,
        fixes: kind.fixes(),
        details,
    }
    .render(context, log)
}

/// How the game goes on without the mod.
fn aftermath(kind: ProblemKind, step: Step, loader: Loader) -> String {
    if loader == Loader::HotReload {
        return "If another build was running, the hot reload host keeps it running, or starts it again.".into();
    }
    if kind == ProblemKind::AlreadyRunning {
        return "The game goes on with the copy that was already running.".into();
    }
    if step != Step::Hooking {
        return "It stopped before it changed anything, so the game runs as it does without the mod."
            .into();
    }
    // Undoing it may have failed too.
    format!(
        "It put back what it had changed, so the game should run as it does without the mod. If the\n\
         game acts strangely, close it and start it without the mod: {}.",
        loader.without_mod()
    )
}

fn render_unavailable(
    unavailable: &[Unavailable],
    context: &Context,
    log: Option<&Path>,
) -> String {
    let mut happened = vec![
        "\
Some of what the mod uses in the game isn't what this version of the mod expects. Most likely
a game update changed it. Until the mod is updated:"
            .to_owned(),
    ];
    happened.extend(unavailable.iter().map(|part| bullet("- ", part.effect)));
    happened.push(
        "The rest of the mod works, and the mod never writes to your saves: you can keep playing\n\
         with it."
            .to_owned(),
    );
    let details = unavailable
        .iter()
        .map(|part| bullet("- ", &format!("{}: {}", part.name, part.error)));
    let Context { title, version, .. } = context;
    Report {
        headline: format!(
            "{title} {version} is running, but parts of it are off: they don't support this version \
             of the game"
        ),
        code: "parts-off",
        happened,
        fixes: &[],
        details: details.collect(),
    }
    .render(context, log)
}

fn render_feature_off(
    feature: &str,
    details: Vec<String>,
    context: &Context,
    log: Option<&Path>,
) -> String {
    let Context { title, version, .. } = context;
    Report {
        headline: format!(
            "{title} {version} turned off one of its features, \"{feature}\": it ran into an unexpected \
             problem"
        ),
        code: "feature-off",
        happened: vec![
            "\
This is most likely a bug in the mod. The feature stays off until you start the game again. The
rest of the mod keeps working, and the mod never writes to your saves: you can keep playing."
                .to_owned(),
        ],
        fixes: &[],
        details: details.iter().map(|detail| bullet("- ", detail)).collect(),
    }
    .render(context, log)
}

/// The parts of a report. All but the headline can have several lines.
struct Report {
    headline: String,
    code: &'static str,
    happened: Vec<String>,
    fixes: &'static [&'static str],
    details: Vec<String>,
}

impl Report {
    fn render(&self, context: &Context, log: Option<&Path>) -> String {
        let homepage = context.homepage.trim_end_matches('/');
        let log = log.map_or("the mod's log".into(), |path| path.display().to_string());
        let mut steps: Vec<String> = self.fixes.iter().map(|&fix| fix.to_owned()).collect();
        steps.push(format!(
            "{} a newer version of {}, which may fix this:\n{homepage}/releases",
            if steps.is_empty() {
                "Look for"
            } else {
                "If that doesn't help, look for"
            },
            context.title,
        ));
        steps.push(format!(
            "If there is none, or it doesn't help, please report the problem, so that it can be fixed:\n\
             {homepage}/issues\n\
             Attach this file: {log}\n\
             (It has the paths of files on your PC, which can include your Windows user name.)"
        ));
        let mut lines = vec![format!("{} [{}]", self.headline, self.code)];
        let mut section = |title: &str, items: &[String]| {
            lines.push(title.to_owned());
            lines.extend(items.iter().map(|item| bullet("  ", item)));
        };
        section("What happened:", &self.happened);
        let steps: Vec<String> = steps
            .iter()
            .enumerate()
            .map(|(i, step)| bullet(&format!("{}. ", i + 1), step))
            .collect();
        section("What to do:", &steps);
        section("Details for the developer:", &self.details);
        section("  Where it happened:", &indented(&context.environment));
        lines.join("\n")
    }
}

fn indented(items: &[String]) -> Vec<String> {
    items.iter().map(|item| bullet("  ", item)).collect()
}

/// `text` after `marker`, with its further lines lined up with the first.
fn bullet(marker: &str, text: &str) -> String {
    let next = format!("\n{}", " ".repeat(marker.len()));
    format!("{marker}{}", text.replace('\n', &next))
}

#[cfg(test)]
mod tests {
    use super::*;

    const KINDS: [ProblemKind; 8] = [
        ProblemKind::GameChanged,
        ProblemKind::SymbolsMissing,
        ProblemKind::SymbolsUnreadable,
        ProblemKind::SymbolsMismatched,
        ProblemKind::CannotWrite,
        ProblemKind::HookingFailed,
        ProblemKind::AlreadyRunning,
        ProblemKind::Unexpected,
    ];
    const LOG: &str = r"G:\Games\Primordialis\my_mod.log";

    fn context(loader: Loader) -> Context {
        Context {
            title: "My Mod",
            version: "1.2.3",
            homepage: "https://example.com/my-mod/",
            loader,
            environment: vec!["Windows 10.0.19045".into(), "Nucleus: not loaded".into()],
        }
    }

    fn rendered(kind: ProblemKind, step: Step, loader: Loader) -> String {
        let problem = Problem {
            kind,
            details: vec!["wall_t is bigger\nexpected 32".into(), "w is gone".into()],
        };
        render(&problem, step, &context(loader), Some(Path::new(LOG)))
    }

    fn unavailable() -> String {
        let parts = [Unavailable {
            name: "light_value",
            effect: "dark areas count as lit",
            error: "function `light_value` not found".into(),
        }];
        render_unavailable(&parts, &context(Loader::LaunchOption), Some(Path::new(LOG)))
    }

    fn feature_off() -> String {
        render_feature_off(
            "map icons",
            vec!["panicked: oops".into()],
            &context(Loader::LaunchOption),
            Some(Path::new(LOG)),
        )
    }

    /// Every report there can be.
    fn every_report() -> Vec<String> {
        let mut reports = vec![unavailable(), feature_off()];
        for kind in KINDS {
            for step in [Step::MatchingGame, Step::Hooking] {
                for loader in [
                    Loader::LaunchOption,
                    Loader::Nucleus,
                    Loader::HotReload,
                    Loader::Unknown,
                ] {
                    reports.push(rendered(kind, step, loader));
                }
            }
        }
        reports
    }

    #[test]
    fn a_report_reads_from_what_happened_to_the_details() {
        let expected = r"My Mod 1.2.3 is off: it doesn't support this version of the game [game-changed]
What happened:
  The mod looks up what it uses in the game each time the game starts, and this time some of it
  isn't what this version of the mod expects. Most likely a game update changed it.
  It stopped before it changed anything, so the game runs as it does without the mod.
  The mod never writes to your saves.
What to do:
  1. Look for a newer version of My Mod, which may fix this:
     https://example.com/my-mod/releases
  2. If there is none, or it doesn't help, please report the problem, so that it can be fixed:
     https://example.com/my-mod/issues
     Attach this file: G:\Games\Primordialis\my_mod.log
     (It has the paths of files on your PC, which can include your Windows user name.)
Details for the developer:
  failed while looking up the game's functions and data in its symbols:
  - wall_t is bigger
    expected 32
  - w is gone
  Where it happened:
    Windows 10.0.19045
    Nucleus: not loaded";
        assert_eq!(
            rendered(
                ProblemKind::GameChanged,
                Step::MatchingGame,
                Loader::LaunchOption
            ),
            expected
        );
    }

    #[test]
    fn every_report_says_what_to_do_and_has_what_a_developer_needs() {
        for report in every_report() {
            for part in [
                "My Mod 1.2.3",
                "What happened:",
                "What to do:\n  1. ",
                "https://example.com/my-mod/releases\n",
                "https://example.com/my-mod/issues\n",
                LOG,
                "Windows user name",
                "never writes to your saves",
                "Details for the developer:",
                "Windows 10.0.19045",
            ] {
                assert!(report.contains(part), "{part} isn't in: {report}");
            }
        }
    }

    /// Players may follow the advice blindly.
    #[test]
    fn no_report_gives_dangerous_advice() {
        for report in every_report() {
            let lower = report.to_lowercase();
            for word in [
                "delete",
                "erase",
                "reinstall",
                "uninstall",
                "administrator",
                "disable",
                "turn off your",
                "detected.bin",
            ] {
                assert!(!lower.contains(word), "{word} is in: {report}");
            }
            for link in lower.match_indices("http").map(|(at, _)| &lower[at..]) {
                assert!(link.starts_with("https://example.com/my-mod/"), "{report}");
            }
            // It puts back files players edited.
            if lower.contains("verify") {
                assert!(lower.contains(r"%appdata%\primordialis"), "{report}");
                assert!(
                    lower.contains("copy those somewhere else first"),
                    "{report}"
                );
            }
        }
    }

    #[test]
    fn only_problems_with_the_games_files_have_steam_check_them() {
        for kind in KINDS {
            let report = rendered(kind, Step::LoadingSymbols, Loader::LaunchOption);
            let game_files = matches!(
                kind,
                ProblemKind::SymbolsMissing
                    | ProblemKind::SymbolsUnreadable
                    | ProblemKind::SymbolsMismatched
            );
            assert_eq!(report.contains("Verify"), game_files, "{report}");
        }
    }

    #[test]
    fn each_kind_has_a_code_of_its_own() {
        for (i, kind) in KINDS.iter().enumerate() {
            assert!(KINDS[..i].iter().all(|other| other.code() != kind.code()));
            let report = rendered(*kind, Step::Starting, Loader::Unknown);
            let headline = report.lines().next().unwrap();
            assert!(headline.ends_with(&format!(" [{}]", kind.code())));
        }
    }

    /// The game only certainly runs as without the mod if the mod hadn't started hooking it, and no
    /// other copy or build of the mod runs.
    #[test]
    fn reports_say_the_game_is_unchanged_only_when_it_is() {
        let unchanged = |kind, step, loader| {
            rendered(kind, step, loader).contains("stopped before it changed anything")
        };
        let (changed, already) = (ProblemKind::GameChanged, ProblemKind::AlreadyRunning);
        assert!(unchanged(changed, Step::MatchingGame, Loader::Nucleus));
        assert!(!unchanged(changed, Step::Hooking, Loader::Nucleus));
        assert!(!unchanged(changed, Step::MatchingGame, Loader::HotReload));
        assert!(!unchanged(already, Step::MatchingGame, Loader::Nucleus));

        let hooking = rendered(
            ProblemKind::HookingFailed,
            Step::Hooking,
            Loader::LaunchOption,
        );
        assert!(hooking.contains("remove `--customdll"), "{hooking}");
    }

    #[test]
    fn parts_that_are_off_are_named_with_what_that_means() {
        let report = unavailable();
        assert!(report.contains("is running, but"), "{report}");
        assert!(report.contains("  - dark areas count as lit\n"), "{report}");
        assert!(
            report.contains("  - light_value: function `light_value` not found\n"),
            "{report}"
        );
        assert!(!report.contains(" is off:"), "{report}");
    }

    #[test]
    fn a_feature_that_is_off_is_named() {
        let report = feature_off();
        assert!(report.contains("\"map icons\""), "{report}");
        assert!(report.contains("  - panicked: oops\n"), "{report}");
    }
}
