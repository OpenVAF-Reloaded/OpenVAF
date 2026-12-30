use std::sync::Arc;
use std::{cell::RefCell, path::PathBuf};

use expect_test::expect_file;
use vfs::{FileId, Vfs, VfsPath};

use crate::{preprocess, Preprocess, SourceProvider};

struct TestSourceProvider {
    vfs: RefCell<Vfs>,
    include_dirs: Arc<[VfsPath]>,
    macro_flags: Arc<[Arc<str>]>,
}

impl TestSourceProvider {
    pub fn new(mut include_dirs: Vec<VfsPath>) -> Self {
        let mut vfs = Vfs::default();
        vfs.insert_std_lib();
        include_dirs.push(VfsPath::new_virtual_path("/std".to_owned()));
        Self {
            vfs: RefCell::new(vfs),
            include_dirs: Arc::from(include_dirs),
            macro_flags: Arc::new([]),
        }
    }

    /// The macros of the command line: `NAME` and `NAME=VALUE`
    fn with_macro_flags(mut self, flags: &[&str]) -> Self {
        self.vfs.borrow_mut().insert_command_line_macros(flags.iter().copied());
        self.macro_flags = flags.iter().map(|flag| Arc::from(*flag)).collect();
        self
    }
}

impl SourceProvider for TestSourceProvider {
    fn include_dirs(&self, _root_file: FileId) -> Arc<[VfsPath]> {
        self.include_dirs.clone()
    }

    fn macro_flags(&self, _file_root: FileId) -> Arc<[Arc<str>]> {
        self.macro_flags.clone()
    }

    fn file_text(&self, file: FileId) -> Result<Arc<str>, crate::FileReadError> {
        let vfs = self.vfs.borrow();
        vfs.file_contents(file).map(Arc::from)
    }

    fn file_path(&self, file: FileId) -> VfsPath {
        self.vfs.borrow().file_path(file)
    }

    fn file_id(&self, path: VfsPath) -> FileId {
        self.vfs.borrow_mut().ensure_file_id(path)
    }
}

fn check_prepocessor(sources: TestSourceProvider, root_file: FileId, test_name: &'static str) {
    let Preprocess { ts, diagnostics, sm } = preprocess(&sources, root_file);
    assert_eq!(diagnostics.as_slice(), &[]);
    let actual_tokens: String = ts.iter().map(|token| format!("{:?}\n", token.kind,)).collect();
    let expected = PathBuf::from(".").join("test_data").join(format!("{}.tokens", test_name));
    expect_file![expected].assert_eq(&actual_tokens);

    let vfs = sources.vfs.borrow();
    let actual_content: String = ts
        .iter()
        .map(|token| {
            let filespan = token.span.to_file_span(&sm);
            let src = vfs.file_contents(filespan.file).unwrap();
            &src[filespan.range]
        })
        .collect();

    let expected = PathBuf::from(".").join("test_data").join(format!("{}_expanded.va", test_name));
    expect_file![expected].assert_eq(&actual_content);
}

fn check_prepocessor_single_file(src: &str, test_name: &'static str) {
    let sources = TestSourceProvider::new(vec![]);
    let file =
        sources.vfs.borrow_mut().add_virt_file("/macro_expansion_test.va", src.to_owned().into());
    check_prepocessor(sources, file, test_name)
}

#[test]
pub fn smoke_test() {
    const SRC: &str = r#"
`define test5(x,y) (x)+(y)
`ifdef test1 ERROR
`endif
`define test2
`ifdef test2 OK1
`endif,
    `ifdef test2 OK2,`define test3 OK3\
OK3L
    `endif
`ifdef test4 ERROR
`else
`define test7(x,y,z) \
/* foo */ \
x*(y%z)\
/* bar */
SMS__
`endif

`ifndef test4
`define test4 OK4
                                            `endif
`test3

,

`ifndef test4
ERROR
`else
`test4
`endif
`test5(Sum1,Sum2)
`define test6(x,y,z) `test5(`test7(x,y,z),f(x/y)*z)
`test6(a,b,c)
"#;

    check_prepocessor_single_file(SRC, "smoke_test")
}

/// `-D WIDTH=6 -D FLAG "-D SUM(x,y)=(x)+(y)"`: a macro of the command line with a text is
/// defined before the file is read, one without a text is defined and expands to nothing.
#[test]
fn command_line_macros() {
    const SRC: &str = r#"
`ifndef WIDTH
`define WIDTH 4
`endif
`ifndef OTHER
`define OTHER 3
`endif
[0:`WIDTH-1] `OTHER
`ifdef FLAG
flag `FLAG;
`endif
`SUM(a,`WIDTH)
"#;
    let sources =
        TestSourceProvider::new(vec![]).with_macro_flags(&["WIDTH=6", "FLAG", "SUM(x,y)=(x)+(y)"]);
    let file =
        sources.vfs.borrow_mut().add_virt_file("/macro_expansion_test.va", SRC.to_owned().into());
    check_prepocessor(sources, file, "command_line_macros")
}

#[test]
fn whitespaces() {
    check_prepocessor_single_file(
        r#"
        `define FOO BAR
        // foo
        `define TEST `FOO\
        BAR
        "#,
        "whitespaces",
    )
}

#[test]
fn condition_enabled() {
    check_prepocessor_single_file(
        r#"
`ifdef DISABLE_STROBE
	`define STROBE(X)
	`define STROBE2(X,Y)
`else
	`define STROBE(X) $strobe(X)
	`define STROBE2(X,Y) $strobe(X,Y)
`endif

`STROBE(foo)
`STROBE2(bar,test)

        "#,
        "condition_enabled",
    )
}

#[test]
fn condition_disabled() {
    check_prepocessor_single_file(
        r#"
`define DISABLE_STROBE
`ifdef DISABLE_STROBE
	`define STROBE(X)
	`define STROBE2(X,Y)
`else
	`define STROBE(X) $strobe(X)
	`define STROBE2(X,Y) $strobe(X,Y)
`endif

`STROBE(foo)
`STROBE2(bar,test)

        "#,
        "condition_disacled",
    )
}

#[test]
fn source_map_triple_replacement() {
    check_prepocessor_single_file(
        r#"
`include "constants.va"

`define y_fv(fv,y);

`define expLin(result, x);

// foo
"#,
        "source_map_triple_replacement",
    )
}

/// The messages of the preprocessor for `src`
fn diagnostics(src: &str) -> Vec<String> {
    let sources = TestSourceProvider::new(vec![]);
    let file =
        sources.vfs.borrow_mut().add_virt_file("/macro_expansion_test.va", src.to_owned().into());
    preprocess(&sources, file).diagnostics.iter().map(|diagnostic| diagnostic.to_string()).collect()
}

/// The text of a macro is not read for directives. `ifdef, `else, `elsif, `endif, `include,
/// `undef and `resetall are an error where the macro is defined, once for each.
#[test]
fn directive_in_macro() {
    assert_eq!(
        diagnostics(
            "`define FIN `endif\n`define COND `ifdef FIN a `else b `endif\n`define INC(x) x `include \"constants.vams\" x\n`define UN `undef FIN\n`define ALT `elsif FIN\nlast\n"
        ),
        [
            "the compiler directive `endif is not supported in the text or an argument of a macro",
            "the compiler directive `ifdef is not supported in the text or an argument of a macro",
            "the compiler directive `else is not supported in the text or an argument of a macro",
            "the compiler directive `endif is not supported in the text or an argument of a macro",
            "the compiler directive `include is not supported in the text or an argument of a macro",
            "the compiler directive `undef is not supported in the text or an argument of a macro",
            "the compiler directive `elsif is not supported in the text or an argument of a macro",
        ]
    );
    // in an argument of the call of a macro as well
    assert_eq!(
        diagnostics("`define ID(x) x\n`define USE `ID(`endif)\nlast\n"),
        ["the compiler directive `endif is not supported in the text or an argument of a macro"]
    );
}

/// A macro whose text calls the macro again, itself or by way of other macros, is an error
/// where it is used, and the call gives no text.
#[test]
fn macro_recursion() {
    assert_eq!(
        diagnostics("`define A x `A y\nfirst `A last\n"),
        ["macro '`A' was called recursively"]
    );
    assert_eq!(
        diagnostics("`define A (`B)\n`define B (`C + 1)\n`define C `A\nfirst `B last\n"),
        ["macro '`B' was called recursively"]
    );
    // in an argument of a call in its own text
    assert_eq!(
        diagnostics("`define ID(x) x\n`define F(x) `ID(`F(x))\n`F(1)\n"),
        ["macro '`F' was called recursively"]
    );
    // defined, and not used
    assert_eq!(diagnostics("`define A `A\nlast\n"), [] as [String; 0]);

    // no recursion: a macro in an argument of its own call, and a macro that the text of
    // another calls twice
    assert_eq!(
        diagnostics(
            "`define MAX(a,b) ((a) > (b) ? (a) : (b))\n`MAX(`MAX(1, 2), `MAX(3, `MAX(4, 5)))\n"
        ),
        [] as [String; 0]
    );
    assert_eq!(
        diagnostics(
            "`define ONE 1\n`define TWO (`ONE + `ONE)\n`define FOUR (`TWO + `TWO)\n`FOUR `FOUR\n"
        ),
        [] as [String; 0]
    );
}

/// Files that include one another are read 100 deep. A file that includes itself reaches
/// the limit.
#[test]
fn include_depth() {
    let sources = TestSourceProvider::new(vec![]);
    let file = sources
        .vfs
        .borrow_mut()
        .add_virt_file("/self.va", "first\n`include \"self.va\"\nlast\n".to_owned().into());
    let Preprocess { ts, diagnostics, .. } = preprocess(&sources, file);
    let messages: Vec<String> =
        diagnostics.iter().map(|diagnostic| diagnostic.to_string()).collect();
    assert_eq!(messages, ["files are included more than 100 deep"]);
    // the file itself and 100 times as an included file: "first" and "last" of each
    let identifiers = ts.iter().filter(|token| format!("{:?}", token.kind) == "IDENT").count();
    assert_eq!(identifiers, 202);
}

/// A file that includes itself twice ends with one error. Without the stop at the first include
/// that is too deep, the number of includes doubles at every level and this test does not end.
#[test]
fn include_self_twice() {
    let include = "`include \"macro_expansion_test.va\"\n";
    assert_eq!(diagnostics(&include.repeat(2)), ["files are included more than 100 deep"]);
}
