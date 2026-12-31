// SPDX-License-Identifier: Apache-2.0
//! Exercise the upstream lexer on Unicode, raw syntax, nested comments and invalid input.
use rustc_lexer::{FrontmatterAllowed, LiteralKind, TokenKind, tokenize};

fn single(text: &str) -> TokenKind {
    let mut tokens = tokenize(text, FrontmatterAllowed::No);
    let token = tokens.next().unwrap();
    assert_eq!(token.len as usize, text.len());
    assert!(tokens.next().is_none());
    token.kind
}

fn main() {
    assert_eq!(single("变量π"), TokenKind::Ident);
    assert_eq!(single("r#match"), TokenKind::RawIdent);
    assert_eq!(single("x🦀"), TokenKind::InvalidIdent);
    assert!(matches!(
        single("r##\"a\"#b\"##"),
        TokenKind::Literal {
            kind: LiteralKind::RawStr { n_hashes: Some(2) },
            ..
        }
    ));
    for (text, expected) in [("/* a /* b */ c */", true), ("/* a /* b */", false)] {
        assert_eq!(
            single(text),
            TokenKind::BlockComment {
                doc_style: None,
                terminated: expected,
            }
        );
    }
    println!("[M18:LEXER] unicode raw-ident emoji raw-string nested unterminated");
}
