//! Removing what identifies a person or a computer from text: local paths,
//! names, keys, invitations and addresses.
//!
//! It errs on the side of removing too much. Full paths are recognised by their
//! shape, so that unknown ones go as well, and run to the next character that a
//! Windows file name cannot contain, because names may contain spaces. Where a
//! file name without its folder ends cannot be seen like that: the names in the
//! library are known, and of others each word that looks like a file goes.

use std::collections::HashMap;

/// Shorter names would take half the text with them.
const MIN_NAME_CHARS: usize = 2;
/// Longer ones are recognised by their beginning, or not at all.
const MAX_NAME_CHARS: usize = 512;
/// Letters and digits in a row that can only be a fingerprint, whole or
/// shortened.
const MIN_HEX: usize = 10;
/// A word of letters and digits this long is an encoded key.
const MIN_KEY: usize = 40;

#[derive(Default)]
pub(super) struct Redactor {
    /// Known names by their [`Fingerprint`]: a library has a great many files.
    names: HashMap<u64, &'static str>,
    /// Characters of the longest one.
    longest: usize,
}

/// Identifies a text whatever its case, and its paths whichever slashes they
/// have and whether or not they are escaped for JSON.
#[derive(Clone, Copy)]
struct Fingerprint {
    hash: u64,
    chars: usize,
    after_slash: bool,
}

impl Fingerprint {
    const EMPTY: Self = Self { hash: 0xcbf2_9ce4_8422_2325, chars: 0, after_slash: false };

    /// Takes the next character; `next` is the one that follows it.
    fn add(&mut self, c: char, next: Option<char>) {
        let escapes = c == '\\' && next == Some('"');
        if escapes || (is_slash(c) && self.after_slash) {
            return;
        }
        self.after_slash = is_slash(c);
        let c = if self.after_slash { '/' } else { lower(c) };
        self.hash = (self.hash ^ u64::from(c)).wrapping_mul(0x0100_0000_01b3);
        self.chars += 1;
    }
}

fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

fn is_slash(c: char) -> bool {
    c == '\\' || c == '/'
}

/// What ends a path: what a Windows file name cannot contain.
fn ends_path(c: char) -> bool {
    matches!(c, '"' | '<' | '>' | '|' | '*' | '?' | ':') || c.is_control()
}

/// Whether a word goes on here. After an escape such as `\n` none does.
fn in_word(text: &[char], at: usize) -> bool {
    at > 0 && text[at - 1].is_alphanumeric() && !(at > 1 && text[at - 2] == '\\')
}

/// A letter, a colon and a slash, where the letter does not end a word such as
/// in `error:\n`.
fn starts_drive(text: &[char], at: usize) -> bool {
    !in_word(text, at)
        && text[at].is_ascii_alphabetic()
        && text.get(at + 1) == Some(&':')
        && text.get(at + 2).copied().is_some_and(is_slash)
}

fn starts_with(text: &[char], at: usize, word: &str) -> bool {
    let mut rest = text[at..].iter();
    word.chars().all(|expected| rest.next().is_some_and(|c| lower(*c) == expected))
}

/// Where the path that begins at `at` continues after its prefix, if one does.
fn path_prefix(text: &[char], at: usize) -> Option<usize> {
    if starts_drive(text, at) {
        return Some(at + 2);
    }
    let c = text[at];
    // `\\server`, `\\?\`, and the same escaped for JSON. `//server` too. After
    // a word it is an escaped slash between two folders.
    if is_slash(c) && text.get(at + 1) == Some(&c) && !in_word(text, at) {
        let mut next = at + text[at..].iter().take_while(|d| **d == c).count();
        if matches!(text.get(next), Some('?' | '.')) && text.get(next + 1).copied().is_some_and(is_slash) {
            next += 1;
            next += text[next..].iter().take_while(|d| is_slash(**d)).count();
            if text.get(next + 1) == Some(&':') {
                return Some(next + 2);
            }
            return Some(next);
        }
        return text.get(next).filter(|d| d.is_alphanumeric() || matches!(d, '$' | '_')).map(|_| next);
    }
    let rooted = ["\\users\\", "/users/", "/home/"];
    rooted.iter().any(|root| starts_with(text, at, root)).then_some(at + 1)
}

/// Addresses with a scheme. One of a file is a path and goes to its end.
fn remove_links(text: &[char]) -> Vec<char> {
    let mut out = Vec::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        if !starts_with(text, at, "://") {
            out.push(text[at]);
            at += 1;
            continue;
        }
        let scheme = out.iter().rev().take_while(|c| c.is_ascii_alphanumeric() || **c == '+').count();
        let start = out.len() - scheme;
        let file = starts_with(&out, start, "file");
        out.truncate(start);
        at += 3;
        while at < text.len() {
            let c = text[at];
            let drive = file && (starts_drive(text, at) || (c == ':' && at > 0 && text[at - 1].is_ascii_alphabetic()));
            let ends = if file { ends_path(c) && !drive } else { c.is_whitespace() || matches!(c, '"' | '<' | '>') };
            if ends {
                break;
            }
            at += 1;
        }
        out.extend(if file { "<path>" } else { "<address>" }.chars());
    }
    out
}

fn remove_paths(text: &[char]) -> Vec<char> {
    let mut out = Vec::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        let Some(mut end) = path_prefix(text, at) else {
            out.push(text[at]);
            at += 1;
            continue;
        };
        // Up to a character no name has, or to where the next path begins.
        while end < text.len() && !ends_path(text[end]) && !starts_drive(text, end) {
            end += 1;
        }
        out.extend("<path>".chars());
        at = end.max(at + 1);
    }
    out
}

fn is_ipv4(word: &str) -> bool {
    let (host, port) = word.split_once(':').unwrap_or((word, "0"));
    let parts: Vec<&str> = host.split('.').collect();
    parts.len() == 4 && parts.iter().all(|part| part.parse::<u8>().is_ok()) && port.parse::<u16>().is_ok()
}

/// Not a time of day, which has two colons and no `::`.
fn is_ipv6(word: &str) -> bool {
    let address = word.split_once('%').map_or(word, |(address, _)| address);
    let colons = address.matches(':').count();
    address.chars().all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.')
        && address.chars().any(|c| c.is_ascii_hexdigit())
        && ((colons >= 2 && address.contains("::")) || colons >= 5)
}

/// As in the ids that this computer made up for its own records.
fn is_uuid(word: &str) -> bool {
    word.len() == 36 && word.split('-').map(str::len).eq([8, 4, 4, 4, 12]) && !word.contains(|c| !is_hex(c) && c != '-')
}

fn is_hex(c: char) -> bool {
    c.is_ascii_hexdigit()
}

fn holds_key(word: &str) -> Option<&'static str> {
    if is_uuid(word) {
        return None;
    }
    let fingerprint = |part: &str| {
        part.len() >= MIN_HEX
            && part.contains(|c: char| c.is_ascii_digit())
            && part.contains(|c: char| !c.is_ascii_digit())
    };
    if word.split(|c| !is_hex(c)).any(fingerprint) {
        return Some("<id>");
    }
    let encoded = |part: &str| {
        part.len() >= MIN_KEY
            && part.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '_'))
            && part.chars().any(|c| c.is_ascii_digit())
            && part.chars().any(|c| c.is_ascii_alphabetic())
    };
    word.split(['/', '.', ':']).any(encoded).then_some("<key>")
}

/// `saves/slot.sav`, `diary.txt`, and also the name of a computer on the
/// internet; not a version, a time, a duration or a speed.
fn is_file(word: &str) -> bool {
    let word = ["\\n", "\\r", "\\t"].iter().fold(word, |word, escape| word.trim_end_matches(escape));
    word.split(':').any(|part| {
        let is_number = |text: &str| text.chars().all(|c| c.is_ascii_digit() || c == '.');
        let mut folders = part.split(is_slash).filter(|name| !name.is_empty());
        if folders.clone().nth(1).is_some() {
            return !part.ends_with("B/s") && !folders.all(is_number);
        }
        let Some((stem, extension)) = part.rsplit_once('.') else { return false };
        let is_extension = (1..=10).contains(&extension.chars().count())
            && extension.chars().all(char::is_alphanumeric)
            && extension.chars().any(char::is_alphabetic);
        let is_quantity = is_number(stem) && !stem.is_empty() && extension.starts_with(|c: char| c.is_ascii_digit());
        // As in "e.g."
        let is_short_form = stem.chars().count() == 1 && extension.chars().count() == 1;
        is_extension && !is_quantity && !is_short_form
    })
}

/// What a single word gives away.
fn replacement(word: &str) -> Option<&'static str> {
    if word.len() > 20 && word.get(..4).is_some_and(|start| start.eq_ignore_ascii_case("udm1")) {
        return Some("<invitation>");
    }
    if word.split_once('@').is_some_and(|(name, host)| !name.is_empty() && host.contains('.')) {
        return Some("<address>");
    }
    if is_ipv4(word) || is_ipv6(word) {
        return Some("<address>");
    }
    holds_key(word).or_else(|| is_file(word).then_some("<file>"))
}

fn ends_word(c: char) -> bool {
    c.is_whitespace() || matches!(c, '"' | '\'' | ',' | ';' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | '=' | '|')
}

fn remove_words(text: &[char]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut word = String::new();
    let finish = |word: &mut String, out: &mut String| {
        // Punctuation of the sentence is not part of an address.
        let core = word.trim_end_matches(['.', ':']);
        let core = if core.ends_with("::") || word.ends_with("::") { word.as_str() } else { core };
        match replacement(core) {
            Some(label) => {
                out.push_str(label);
                out.push_str(&word[core.len()..]);
            }
            None => out.push_str(word),
        }
        word.clear();
    };
    for &c in text {
        if ends_word(c) {
            finish(&mut word, &mut out);
            out.push(c);
        } else {
            word.push(c);
        }
    }
    finish(&mut word, &mut out);
    out
}

impl Redactor {
    /// A name to remove wherever it stands as a word of its own, in any case.
    /// The first label of a name stays.
    pub(super) fn name(&mut self, name: &str, label: &'static str) {
        let mut print = Fingerprint::EMPTY;
        for c in name.trim().chars().take(MAX_NAME_CHARS) {
            print.add(c, None);
        }
        if print.chars >= MIN_NAME_CHARS {
            self.names.entry(print.hash).or_insert(label);
            self.longest = self.longest.max(print.chars);
        }
    }

    /// A file of the library, by its path inside the item. Names that could be
    /// any word are only removed as part of the path.
    pub(super) fn file(&mut self, path: &str) {
        let mut add = |name: &str, label| {
            if name.contains([' ', '.', '/']) {
                self.name(name, label);
            }
        };
        add(path, "<file>");
        let mut rest = path;
        while let Some((folder, name)) = rest.rsplit_once('/') {
            add(name, "<file>");
            add(folder, "<folder>");
            rest = folder;
        }
    }

    /// The longest known name that begins at `at`: where it ends, and its label.
    fn known(&self, text: &[char], at: usize) -> Option<(usize, &'static str)> {
        let mut print = Fingerprint::EMPTY;
        let mut found = None;
        for (end, &c) in text.iter().enumerate().skip(at) {
            let next = text.get(end + 1).copied();
            print.add(c, next);
            if print.chars > self.longest {
                break;
            }
            if next.is_none_or(|c| !c.is_alphanumeric())
                && let Some(label) = self.names.get(&print.hash)
            {
                found = Some((end + 1, *label));
            }
        }
        found
    }

    fn remove_names(&self, text: &[char]) -> Vec<char> {
        let mut out = Vec::with_capacity(text.len());
        let mut at = 0;
        while at < text.len() {
            let begins = at == 0 || !text[at - 1].is_alphanumeric();
            if let Some((end, label)) = begins.then(|| self.known(text, at)).flatten() {
                out.extend(label.chars());
                at = end;
            } else {
                out.push(text[at]);
                at += 1;
            }
        }
        out
    }

    /// The text without what identifies anybody, line by line.
    pub(super) fn clean(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        for line in text.split_inclusive('\n') {
            let end = line.len() - line.trim_end_matches(['\r', '\n']).len();
            let chars: Vec<char> = line[..line.len() - end].chars().collect();
            let chars = self.remove_names(&remove_paths(&remove_links(&chars)));
            out.push_str(&remove_words(&chars));
            out.push_str(&line[line.len() - end..]);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::Redactor;

    fn redactor() -> Redactor {
        let mut redactor = Redactor::default();
        redactor.name("Robin F", "<user>");
        redactor.name("robin", "<user>");
        redactor.name("DESKTOP-42", "<computer>");
        redactor.name("Zoë", "<friend>");
        redactor.name("x", "<never>");
        redactor
    }

    #[track_caller]
    fn check(input: &str, expected: &str) {
        assert_eq!(redactor().clean(input), expected, "{input}");
    }

    #[test]
    fn paths_in_every_spelling_are_removed() {
        check(r"could not open C:\Users\robin\My Games\Secret Game\a.pak: denied", "could not open <path>: denied");
        check(r"could not open d:/Stuff (old)/it's here/a b.txt", "could not open <path>");
        check(r"read \\nas-box\share name\Private Folder\x: gone", "read <path>: gone");
        check(r"read \\?\E:\Deep Folder\x, F:\Other Folder\y", "read <path><path>");
        check(r"read \\?\UNC\nas\Family Photos\x", "read <path>");
        check(r#"{"root":"C:\\Users\\Bob Smith\\Games","n":1}"#, r#"{"root":"<path>","n":1}"#);
        check(r#"{"root":"\\\\nas\\Bob Smith\\x"}"#, r#"{"root":"<path>"}"#);
        check(r#"error:\nC:\Secret Place\x"#, r#"error:\n<path>"#);
        check(r#"Os { path: "Z:\\Kids\\diary.txt" }"#, r#"Os { path: "<path>" }"#);
        check(r"\USERS\Bob\Desktop\x and /home/bob/some file", "<path>");
        check("open file:///C:/My Games/x.bin failed", "open <path>");
        check("//nas/share/folder name", "<path>");
        check(r"C:\A\B: C:\Hidden\C", "<path>: <path>");
    }

    #[test]
    fn files_are_removed_without_their_folder_as_well() {
        let mut redactor = redactor();
        redactor.file("Saves of Bob/Bob's diary (old).txt");
        redactor.file("music/readme");
        for (input, expected) in [
            ("Saves of Bob/Bob's diary (old).txt changed since then", "<file> changed since then"),
            (r"saves of bob\\bob's diary (old).txt, music\readme", "<file>, <file>"),
            (r#"{"detail":"Bob's diary (old).txt is a link"}"#, r#"{"detail":"<file> is a link"}"#),
            ("no copy in Saves of Bob", "no copy in <folder>"),
            ("please readme", "please readme"),
            // Files nobody knows.
            (
                "your changes would be overwritten: a/b, diary.txt and 3 more",
                "your changes would be overwritten: <file>, <file> and 3 more",
            ),
            (r"could not save cache\Kids.dat: denied", "could not save <file>: denied"),
            ("lookup of relay.my-home.example:443 failed", "lookup of <file> failed"),
        ] {
            assert_eq!(redactor.clean(input), expected);
        }
    }

    #[test]
    fn names_with_quotes_are_found_in_json() {
        let mut redactor = Redactor::default();
        redactor.name("Bob \"The Man\" Smith", "<device>");
        assert_eq!(redactor.clean(r#"{"by":"Bob \"The Man\" Smith"}"#), r#"{"by":"<device>"}"#);
        assert_eq!(redactor.clean(r#"from Bob "The Man" Smith."#), "from <device>.");
    }

    #[test]
    fn many_names_take_no_longer_than_a_few() {
        let mut redactor = Redactor::default();
        for number in 0..200_000 {
            redactor.file(&format!("content/level {}/part {number}.pak", number % 100));
        }
        let line = "WARN content/level 7/part 107.pak changed since it was scanned; content is content\n";
        let started = std::time::Instant::now();
        let cleaned = redactor.clean(&line.repeat(6_000));
        assert!(cleaned.lines().all(|line| line.starts_with("WARN <file> changed")), "{}", &cleaned[..200]);
        assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
    }

    #[test]
    fn names_go_as_whole_words_in_any_case() {
        check("Robin F opened it; ROBIN too", "<user> opened it; <user> too");
        check("desktop-42 and zoë", "<computer> and <friend>");
        check("robinson is another word, x stays", "robinson is another word, x stays");
        check("folder_robin-7", "folder_<user>-7");
    }

    #[test]
    fn keys_invitations_and_addresses_are_removed() {
        let hex = "9f".repeat(32);
        check(&format!("device {hex} joined"), "device <id> joined");
        check("kept BuildId(1a2b3c4d5e6f) of 1700000000", "kept BuildId(<id>) of 1700000000");
        check("key=k51qzi5uqu5dlvj2baxnqndepeb86cbk3ng7n3i46uzyxzyqj2xjonzllnv0v8 end", "key=<key> end");
        check("invite udm1qpzry9x8gf2tvdw0s3jn54khce6mua7l accepted", "invite <invitation> accepted");
        check("peer 192.168.1.20:51820, [fe80::1c2a%12]:443.", "peer <address>, [<address>]:443.");
        check("2001:db8:0:0:0:0:2:1 and ::1.", "<address> and <address>.");
        check("relay https://relay.example.org:443/x?q=1 gave up", "relay <address> gave up");
        check("mail bob@example.org.", "mail <address>.");
    }

    #[test]
    fn what_helps_to_find_a_fault_stays() {
        for kept in [
            "2026-12-28T12:34:56.123456Z  INFO udm_engine::keeping::cleanup: freed 12 blocks",
            "item 550e8400-e29b-41d4-a716-446655440000 failed: the data is damaged (os error 32)",
            "version 1.4.2 of 3 files, 0.5 MB/s, udm::scan, ratio 12:30, took 1.5s (e.g. 3/4)",
        ] {
            check(kept, kept);
        }
        check("first\r\nC:\\x\r\nlast\n", "first\r\n<path>\r\nlast\n");
    }
}
