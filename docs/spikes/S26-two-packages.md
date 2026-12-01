# S26 - a packaged host and a packaged provider (2026-12-01)

**Question.** With QCView AND a frame provider each installed as a package on Windows (test identities, signed
with the machine's development certificate): does QCView find the provider's description, start it, share
memory and a block on the GPU with it, and leave no provider process behind?

**Why it was asked.** Until now a provider wrote its description under `%APPDATA%`. A packaged program's new
files there go to a store of its own that another package does not see, and a packaged program's own path
changes with every version. Proven before (row 631): a packaged QCView with an UNPACKAGED provider.

**What was changed to ask it** (row 638):
- the providers' folder on Windows is `%USERPROFILE%\minplatform\frame-providers` (outside AppData, as another
  program of the family keeps its data for the same reason); the old place is still read after it;
- a description may name an app execution alias as its program: `described::installed_in` takes a link for a
  program where the plain question about a file does not follow it;
- the provider, when it runs from a package, writes its alias's path
  (`%LOCALAPPDATA%\Microsoft\WindowsApps\<alias>.exe`) instead of its own.

**Pass bar.** A clip of each of two kinds plays in the packaged QCView through the packaged provider, on the GPU
where the setting asks for it, and no provider process outlives QCView.

**Result: PASSED.**
- The provider, started once through its alias with `describe`, wrote its description into the profile folder,
  naming the alias. Nothing landed in its package's private store.
- QCView (`--shots`, from its own package, started through its alias) opened a clip of each kind. While it ran,
  the provider's process was the one inside the provider's package under `WindowsApps`.
- QCView's log: "85 frames of 36 MB on the GPU" and the like for both clips - the block on the GPU is shared
  between the two packages. The two pictures saved by the harness are the clips' pictures.
- After QCView quit, no provider process was left.

**Not asked here.** A provider that was
never started by its user (it has no description until its first start); two versions of a provider installed at
once; a machine where the alias is switched off in the system's settings (a user can do that: the description
then names a program that does not start, and the clip fails with the provider's name in the message).

**Asked afterwards (2026-12-01): QCView ended by force.** The packaged QCView, playing a clip from a block on the
GPU through the packaged provider, was ended with a forced stop, twice. Both times the provider's process was
gone 0.3 s later and no QCView was left. (The harness's isolation variables reach a program started through its
alias: the test wrote its log and settings into a folder of its own.) The same on macOS with a bundled provider:
gone within 0.1 s, twice.

**Verdict.** The plan holds as ruled: the folder outside AppData, the alias in the description. The spike's code
is the real change and stays.
