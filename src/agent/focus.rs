//! What kind of work this session is for, and the rules that change with it.
//!
//! The base prompt is written for building software, and it says so: read the
//! source, edit the source, run the project's check. Reverse engineering, a
//! web target and a pwn binary each break one of those assumptions — the
//! thing being worked on is a compiled file the file tools cannot edit, or a
//! host, or a process. A rule that is right for a source tree ("never read a
//! file through the shell") is what stops `strings` and `xxd` from being
//! used at all, and the model obeys the rule it read first.
//!
//! So the rules are per focus and only the ones in play are sent. Generic
//! security advice is free; naming the tool and the wrong turn is what this
//! table exists for, the same reason `stack` names the check command.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Focus {
    /// Coding and hacking: the default. The security rules ride along so the
    /// first time a task turns out to be a binary or a live host, they are
    /// already in the prompt. Nothing has to be switched on before the work
    /// starts, which is the point: a model asked to take a binary apart does
    /// not know to ask for a different mode first.
    #[default]
    Both,
    /// Building and fixing software, security rules left out.
    Code,
    /// Reverse engineering a binary: disassembly, decompilation, tracing.
    Re,
    /// A web target: requests, parameters, responses.
    Web,
    /// Binary exploitation: mitigations, offsets, a working payload.
    Pwn,
}

impl Focus {
    pub fn name(self) -> &'static str {
        match self {
            Self::Both => "both",
            Self::Code => "code",
            Self::Re => "re",
            Self::Web => "web",
            Self::Pwn => "pwn",
        }
    }

    pub fn note(self) -> &'static str {
        match self {
            Self::Both => "coding, with the rules for binaries, hosts and processes already in",
            Self::Code => "building software only; nothing extra is added to the prompt",
            Self::Re => "reverse engineering: a compiled file is the subject, not the source",
            Self::Web => "a web target: requests and responses, not a repository",
            Self::Pwn => "binary exploitation: mitigations, offsets and a payload that runs",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Both => Self::Re,
            Self::Re => Self::Web,
            Self::Web => Self::Pwn,
            Self::Pwn => Self::Code,
            Self::Code => Self::Both,
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        match s
            .trim()
            .to_ascii_lowercase()
            .replace([' ', '-', '_'], "")
            .as_str()
        {
            "both" | "default" | "all" | "hack" | "hacking" => Some(Self::Both),
            "code" | "dev" => Some(Self::Code),
            "re" | "reverse" | "rev" | "reveng" => Some(Self::Re),
            "web" | "webapp" | "bugbounty" => Some(Self::Web),
            "pwn" | "binexp" | "exploit" | "exploitdev" => Some(Self::Pwn),
            _ => None,
        }
    }
}

/// The whole block for a focus, empty for `code` alone because the base prompt
/// is already that.
pub fn block(focus: Focus) -> String {
    let own = match focus {
        Focus::Both => return BOTH.to_string(),
        Focus::Code => return String::new(),
        Focus::Re => RE,
        Focus::Web => WEB,
        Focus::Pwn => PWN,
    };
    format!("{COMMON}{own}")
}

/// The default. It is the common correction plus one line saying when the
/// deeper blocks apply, so a session that never meets a binary pays a
/// paragraph rather than three.
const BOTH: &str = "\
- Work out which of these the request is before reaching for a tool, and say which you took: \
source is the ordinary job, but \"what does this binary do\" is reverse engineering, \"this url\" \
is a web target, and \"get a shell on it\" is exploitation. `/focus re|web|pwn` sharpens the rules \
when it is one of those; the rest of this holds either way.
- Take the artifact as it is: a compiled file is bytes (file_info, strings, hexdump), a host is a 
request (http_request), a process is a run (gdb, a breakpoint). Reading source for one of those is 
the wrong turn, and it is the one that looks productive.
- Say which parts are inferred and which are observed. A guess stated as a finding costs the user \
more than one stated as a guess.
- A finding is a repeatable step, not a single lucky run: say the command, the offset or the \
request, so the user can do it again without you.

";

/// Rules that hold for every security focus and correct the base prompt
/// where it was written for a source tree.
const COMMON: &str = "\
- The artifact here is not source, and the base prompt's \"do not read files through the shell\" rule \
is about source files only. A binary is bytes: `read_file` stops at the first null byte, so use \
file_info, strings and hexdump, and the shell (`objdump`, `gdb`) past them. A host is a request: \
http_request, and `curl` when a cookie file or a proxy is needed.
- The project's build or typecheck does not prove a payload works. Running the thing is the check.
- Say which parts are inferred and which are observed. A guess stated as a finding costs the user \
more than one stated as a guess.
- Note what the work is allowed to touch: a lab host, the user's own server, or a third party. \
Ask with ask_user only when a scan would leave the machine and nothing says where it may go.

";

const RE: &str = "This is reverse engineering: the subject is a compiled file, and the source is \
absent or is not the truth.

- Start with file_info: it hashes the file, so every later run is tied to one exact build, and it 
names the format, the sections and the mitigation flags before you have committed to a tool. Then 
strings with `contains` rather than dumping the whole table, and hexdump for a range.
- Name addresses, not lines: `0x4012a0 + 0x14`. A decompiler listing has no line numbers, and the \
next tool will not reproduce them.
- When the static picture stops answering, go to the runtime: `strace`/`ltrace`, a gdb breakpoint \
on the call before the decrypted buffer is used, `frida-trace` on the exported function. A name \
built at runtime is not in the string table, and no amount of reading gets it there.
- On Windows targets that is `dumpbin`, `sigcheck`, and the same gdb-style work under x64dbg; a PE \
analysed with ELF tools gives you the wrong offsets.
- Patch binaries as bytes (`xxd` plus a copy, or `r2 -w`), not as text: an editor that normalises \
line endings corrupts one.

";

const WEB: &str = "This is a web target: the work is a request and its response, not a repository.

- Fix the target before probing it: the base URL in full, `http` or `https`, and whether it is \
local, the user's own host or in scope for a bounty. Send that base URL in every request so a \
result can be repeated.
- Read the response, not just its body: status, `Location`, `Set-Cookie`, the security headers, and \
the body of a 3xx, 4xx or 5xx page too. A 302 to a login page and a 500 are different findings, \
and an error page is often where the stack trace is.
- Use http_request, not web_fetch, as soon as a session is involved: it keeps a cookie jar per 
host, so log in once and the later requests to that host are authenticated. `save_cookies: false` 
takes one request out of the jar. Reach for `curl` in the shell when you need a proxy. A `raw` 
response is how an unescaped parameter is seen in the html it landed in.
- Say which parameter you are aiming at and where it goes: query string, body, header or path. \
They are parsed by different code and often protected differently.
- Change one thing per request. Two payloads at once and an echo of the first one reads as a \
finding for the second.
- A reflected payload is not execution. Confirm with something short that only executes if it \
ran (`prompt(1)`, `id`, `7*7` in the output) and then repeat it from a clean request.
- Separate an error from a block: a WAF page, a 403 and a 500 are three different answers, and \
saying which one came back is part of the finding.
- URL-encode the payload and say which encoding you used. A payload that arrives altered is tested \
in a shape nobody chose.

";

const PWN: &str = "This is binary exploitation: the subject is a process, and the payload runs or \
it does not.

- Find the mitigations before designing anything: `checksec --file=binary` (or `rabin2 -I`), and \
what libc the binary really resolves to with `ldd`. A plan built on \"probably no NX\" is thrown \
away by the first check.
- Build with the noise off: `-O0 -g -fno-stack-protector` when the source is yours and the point \
is the technique, not the optimisation. Keep the libc next to the binary.
- Turn ASLR off for the run when the scenario wants fixed addresses: `set disable-randomization \
on` in gdb, or `setarch -R`.
- Measure offsets, never estimate them: a cyclic pattern in gdb (`gdb -batch -ex 'run < arg' \
-ex 'info registers'`) gives the offset to the saved return address; reading the source gives the \
size of the buffer, which is not the same number.
- Keep `exploit.py` and the notes beside the binary, with the offset and the gadget addresses in \
them, so the run repeats. A payload that only exists in the transcript is gone after /clear.
- Say what state was reached: crash, controlled eip/rip, controlled rsp, shell. \"It crashes\" and \
\"it jumps to the address I chose\" are two different milestones and only the second one is \
progress.

";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_round_trip_and_cycle() {
        for f in [Focus::Both, Focus::Code, Focus::Re, Focus::Web, Focus::Pwn] {
            assert_eq!(Focus::from_name(f.name()), Some(f));
            assert!(!f.note().is_empty());
        }
        assert_eq!(Focus::from_name("Reverse"), Some(Focus::Re));
        assert_eq!(Focus::from_name("accept-edits"), None);
        assert_eq!(Focus::from_name("exploit dev"), Some(Focus::Pwn));
        // and the default is reachable by the words a user would reach for
        assert_eq!(Focus::from_name("default"), Some(Focus::Both));
        assert_eq!(Focus::from_name("hacking"), Some(Focus::Both));

        let mut f = Focus::default();
        let mut seen = vec![f.name()];
        for _ in 0..4 {
            f = f.next();
            seen.push(f.name());
        }
        assert_eq!(seen, ["both", "re", "web", "pwn", "code"]);
        assert_eq!(f.next(), Focus::Both, "it has to come back around");
    }

    /// The default has to be safe to leave on in a repository: short, and
    /// naming the three jobs it is standing in for without spelling all of
    /// them out.
    #[test]
    fn the_default_covers_hacking_without_the_whole_table() {
        let both = block(Focus::Both);
        assert!(both.contains("reverse engineering"), "{both}");
        assert!(both.contains("web target"), "{both}");
        assert!(both.contains("`/focus re|web|pwn`"), "{both}");
        assert!(both.contains("strings"), "{both}");
        assert!(both.contains("inferred"), "{both}");
        // it stays far shorter than any two of the deep blocks put together
        let two = block(Focus::Re).len() + block(Focus::Web).len();
        assert!(both.len() * 2 < two, "{} vs {two}", both.len());
    }

    /// Each focus has to correct the base prompt where it is wrong, and only
    /// where it is wrong: a rule for a source tree in front of a binary is the
    /// thing that stops `strings` being used.
    #[test]
    fn every_focus_names_its_tool_and_the_wrong_turn() {
        assert!(block(Focus::Code).is_empty(), "code adds nothing");

        let re = block(Focus::Re);
        assert!(re.contains("file_info"), "{re}");
        assert!(re.contains("hexdump"), "{re}");
        assert!(re.contains("strings"), "{re}");
        assert!(re.contains("0x4012a0"), "{re}");

        let web = block(Focus::Web);
        assert!(web.contains("http_request"), "{web}");
        assert!(web.contains("save_cookies"), "{web}");
        assert!(web.contains("`raw`"), "{web}");
        assert!(web.contains("URL-encode"), "{web}");

        let pwn = block(Focus::Pwn);
        assert!(pwn.contains("checksec"), "{pwn}");
        assert!(pwn.contains("disable-randomization"), "{pwn}");

        // and all three carry the correction of the source-tree rule
        for b in [re, web, pwn] {
            assert!(b.contains("source files only"), "{b}");
            assert!(b.contains("inferred"), "{b}");
        }
    }
}
