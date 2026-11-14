use plainbase_domain::principal::{HashCookie, TokenMinter, parse_token};
use plainbase_domain::principal::{
    SessionTokenMinter as SessionPort, SetupTokenMinter as SetupPort,
};
use plainbase_security::{ApiTokenMinter, SessionTokenMinter, SetupTokenMinter, TokenHasher};

#[test]
fn public_hasher_only_constructors_mint_valid_distinct_tokens() {
    let kinds = include_str!("fixtures/minters.txt");
    let mut cases = 0;
    for kind in kinds.lines() {
        match kind {
            "api" => {
                let minter = ApiTokenMinter::with_hasher(TokenHasher);
                let first = minter.mint();
                let parsed = parse_token(&first.plaintext).unwrap();
                assert!(TokenHasher.verify(&parsed.secret, Some(&first.secret_hash)));
                assert_ne!(first.plaintext, minter.mint().plaintext);
            }
            "session" => {
                let minter = SessionTokenMinter::with_hasher(TokenHasher);
                let first = minter.mint();
                assert_eq!(first.token_hash, TokenHasher.hash_cookie(&first.plaintext));
                let second = minter.mint();
                assert_ne!(first.plaintext, second.plaintext);
                assert_ne!(first.csrf_token, second.csrf_token);
            }
            "setup" => {
                let minter = SetupTokenMinter::with_hasher(TokenHasher);
                let first = minter.mint();
                assert_eq!(first.token_hash, TokenHasher.hash_cookie(&first.plaintext));
                assert_ne!(first.plaintext, minter.mint().plaintext);
            }
            _ => panic!("unknown minter fixture"),
        }
        cases += 1;
    }
    assert_eq!(cases, 3);
}
