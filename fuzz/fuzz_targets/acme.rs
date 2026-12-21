// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    mailcraft_net::acme::read_for_fuzzing(data);
    let _ = mailcraft_smime::enrollment::chain_from_pem(data);
    let _ = mailcraft_smime::enrollment::authority(data, 1_798_000_000);
});
