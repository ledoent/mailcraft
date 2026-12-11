// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

use super::*;

#[test]
fn organisation_sign_in_and_saved_account_use_the_same_registration() {
    for email in ["noor@TEAM.example", "noor@second.example"] {
        let mut a = app(false);
        a.ui.microsoft_client_id = APP_ID.into();
        let asked = lookups(&mut a, None);
        let mut tokens = signed_in("Noor");
        tokens.email = email.into();
        let signed = sign_ins(&mut a, Some(Ok(tokens)));
        let mut h = open(a, json!({}));
        connect(&mut h, email);
        h.run_steps(4);
        assert_eq!(page(&h), Some(Page::Done));
        assert!(asked.lock().unwrap().is_empty());
        assert_eq!(signed.lock().unwrap()[0].1, env!("MAILCRAFT_ORG_CLIENT_ID"));
        let account = &h.state().session.mailbox.accounts[0];
        assert_eq!(account.kind, AccountKind::Microsoft);
        let oauth = account.oauth.as_ref().unwrap();
        assert_eq!(oauth.client_id, env!("MAILCRAFT_ORG_CLIENT_ID"));
        assert_eq!(oauth.tenant, env!("MAILCRAFT_ORG_TENANT"));
        assert_eq!(h.state().ui.microsoft_client_id, APP_ID);
    }
}

#[test]
fn unrelated_domains_keep_the_installation_default() {
    for email in ["noor@sub.team.example", "noor@otherteam.example", "noor@team.example.example", "noor@example.org"] {
        assert!(!organisation_address(email));
    }
}
