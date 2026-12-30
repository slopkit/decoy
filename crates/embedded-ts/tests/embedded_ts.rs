use std::time::Duration;

use embedded_ts::{Fault, Limits, Scripts, erase, transpile};

fn one(js: &str) -> Scripts {
    let mut scripts = Scripts::default();
    scripts.add("main", js);
    scripts
}

fn call(scripts: &Scripts, function: &str, args: &[&str]) -> Result<String, Fault> {
    scripts.call("main", function, args, Limits::default(), |_| {})
}

#[test]
fn calls_a_function_with_linked_modules() {
    let mut scripts = one("import { twice } from './x.ts'; export default (a) => twice(a);");
    scripts.add("lib", "export const twice = (a) => a + a;");
    scripts.link("main", "./x.ts", "lib");
    assert_eq!(
        call(&scripts, "(m, a) => m.default(a)", &["ab"]),
        Ok("abab".into())
    );
    assert_eq!(
        call(&scripts, "async (m, a) => m.default(a)", &["ab"]),
        Ok("abab".into())
    );
}

#[test]
fn an_import_that_is_not_linked_is_refused() {
    let out = call(&one("import 'node:fs'; export default 1;"), "() => ''", &[]);
    assert!(out.unwrap_err().to_string().contains("node:fs"));
}

#[test]
fn stops_what_spins_and_what_waits_for_ever() {
    let limits = Limits {
        time: Duration::from_millis(50),
        ..Limits::default()
    };
    let spin = one("").call("main", "() => { for (;;); }", &[], limits, |_| {});
    assert_eq!(spin, Err(Fault::TooLong(limits.time)));
    let wait = call(&one(""), "() => new Promise(() => {})", &[]);
    assert_eq!(wait, Err(Fault::NeverFinished));
}

#[test]
fn erasing_keeps_every_place() {
    let source = "import type { A } from './a.ts';\nimport { b } from './b.ts';\nconst x: A = b;\nexport default () => { throw new Error('no'); };\n";
    let out = erase("w.ts", source).unwrap();
    assert_eq!(out.imports, ["./b.ts"]);
    assert_eq!(out.js.lines().count(), source.lines().count());
    let mut scripts = Scripts::default();
    scripts.add("w.ts", out.js);
    scripts.add("b", "export const b = 1;");
    scripts.link("w.ts", "./b.ts", "b");
    let thrown = scripts.call("w.ts", "(m) => m.default()", &[], Limits::default(), |_| {});
    let Err(Fault::Threw { message, stack }) = thrown else {
        panic!("{thrown:?}")
    };
    assert_eq!(message, "Error: no");
    assert!(stack.contains("w.ts:4:"), "{stack}");
}

#[test]
fn an_enum_is_compiled_or_refused_with_its_place() {
    let source = "const a = 1;\nexport enum E { A }\n";
    assert!(transpile("w.ts", source).unwrap().js.contains("E"));
    let why = erase("w.ts", source).err().unwrap();
    assert!(why.starts_with("w.ts:2:"), "{why}");
    assert!(
        erase("w.ts", "const = 1;")
            .err()
            .unwrap()
            .starts_with("w.ts:1:7: ")
    );
}

#[test]
fn has_web_apis_when_asked() {
    let mut scripts = one("");
    scripts.prelude(embedded_ts::WEB);
    let host = "(m, url) => new URL(url).host";
    assert_eq!(call(&scripts, host, &["https://a.b/c"]), Ok("a.b".into()));
}
