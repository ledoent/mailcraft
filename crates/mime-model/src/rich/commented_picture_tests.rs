// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A draft read back with its pictures (#2579): an `<img>` the reading of the text doesn't find
//! (in an HTML comment, in another tag's quoted value, in a `<style>`) is never asked about, so a
//! picture is never taken with the `alt` and `width` of a tag the text doesn't show. A comment or
//! a tag ends where the reading of the text ends it.

use proptest::prelude::*;

use super::*;

/// The `alt` of each `<img>` that `claim` is asked about while `html` is read back (each taken
/// under a new id, from 1), and the pictures the text then holds.
fn asked(html: &str) -> (Vec<String>, Vec<u32>) {
    let mut asked: Vec<String> = Vec::new();
    let back = from_html_with_pictures(html, &mut |img| {
        asked.push(img.alt.clone());
        u32::try_from(asked.len()).ok()
    });
    (asked, back.pictures())
}

fn img(alt: &str) -> String {
    format!("<img src=\"cid:chart@example.org\" alt=\"{alt}\" width=\"120\">")
}

#[test]
fn an_img_in_a_comment_is_never_asked_about() {
    let cases = [
        (format!("<!-- {} --><p>See{}</p>", img("hidden"), img("shown")), vec!["shown"]),
        (format!("<p>See{}</p><!--{}-->", img("shown"), img("hidden")), vec!["shown"]),
        (format!("<!-- {} --><p>See{}</p>", img("hidden").to_uppercase(), img("shown")), vec!["shown"]),
        // `<!-->` and `<!--->` are comments ended where they start.
        (format!("<p><!-->{}<!--->{}</p>", img("one"), img("two")), vec!["one", "two"]),
        // `--!>` and `-- >` don't end one; `-->` does.
        (format!("<!-- --!>{} -- >{} --><p>{}</p>", img("hidden"), img("also hidden"), img("shown")), vec!["shown"]),
        // One never ended runs to the end of the HTML.
        (format!("<p>See{}</p><!-- {}", img("shown"), img("hidden")), vec!["shown"]),
        // A `-->` with no comment open is text.
        (format!("<p>a --> b{}</p>", img("shown")), vec!["shown"]),
    ];
    for (html, shown) in cases {
        let (asked, pictures) = asked(&html);
        assert_eq!(asked, shown, "{html}");
        assert_eq!(pictures, (1..=u32::try_from(asked.len()).unwrap()).collect::<Vec<_>>(), "each where it was: {html}");
    }
}

/// A `<!--` the reading of the text takes for something else (a quoted value, an end tag, a
/// doctype, the content of a `<style>` or a `<textarea>`) opens no comment: the `<img>` after it,
/// which the text shows, is asked about (#2579, review of #2764). So too in an `<img>` too long
/// to be read for a picture, which is stepped over whole.
#[test]
fn a_comment_opener_inside_a_tag_or_text_hides_no_img_after_it() {
    let shown = format!("<p>See{}</p>", img("shown"));
    let cases = [
        "<div title=\"<!--\">text</div><img src=\"cid:pic-1048576\" alt=\"shown\">".to_string(),
        format!("<div title='<!--'>text</div>{shown}"),
        format!("<div title = \"a <!-- b\" class=x>text</div>{shown}"),
        format!("<p>text</p title=\"<!--\">{shown}"),
        format!("<!doctype html <!-- >{shown}"),
        format!("<style>/* <!-- */</style>{shown}"),
        format!("<textarea><!--</textarea>{shown}"),
        format!("<title>a <!-- b</title>{shown}"),
        format!("<img src=\"data:image/png;base64,{}\" alt=\"<!--\">{shown}", "A".repeat(MAX_TAG)),
    ];
    for html in cases {
        let (asked, pictures) = asked(&html);
        assert_eq!(asked, ["shown"], "{html}");
        assert_eq!(pictures, [1], "{html}");
    }
}

/// An `<img` the reading of the text takes for no tag (in a quoted value, in a `<style>`, a
/// `<textarea>`) shows nothing and is never asked about, while a comment after a tag still hides
/// one.
#[test]
fn an_img_the_reading_takes_for_no_tag_is_never_asked_about() {
    let cases = [
        format!("<div title='{}'>text</div><p>See{}</p>", img("hidden"), img("shown")),
        format!("<style>{}</style><p>See{}</p>", img("hidden"), img("shown")),
        format!("<textarea>{}</textarea><p>See{}</p>", img("hidden"), img("shown")),
        format!("<div title=\"x\"><!-- {} --><p>See{}</p></div>", img("hidden"), img("shown")),
        format!("<p>a<imgx title=\"{}\">b{}</p>", img("hidden").replace('"', "'"), img("shown")),
    ];
    for html in cases {
        let (asked, pictures) = asked(&html);
        assert_eq!(asked, ["shown"], "{html}");
        assert_eq!(pictures, [1], "{html}");
    }
}

fn piece() -> impl Strategy<Value = &'static str> {
    let img = "<img src=\"cid:chart@example.org\">";
    prop::sample::select(vec![
        "<!--",
        "-->",
        "--!>",
        "<!-->",
        "<!--->",
        "-",
        "!",
        ">",
        " ",
        "x",
        "<p>",
        "</p>",
        img,
        // Tags whose quoted values, and elements whose content, can hold a `<!--` or an `<img`.
        "<div title=\"",
        "<div title='",
        "<b class=",
        "</p title=\"",
        "\"",
        "'",
        "<",
        "</",
        "<!doctype ",
        "<?x ",
        "<style>",
        "</style>",
        "<textarea>",
        "</textarea>",
    ])
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    /// Whatever comments, tags and quotes the HTML has, the `<img>`s asked about are the ones the
    /// text shows: each stands in the text, and there are as many as the reading of the text finds.
    #[test]
    fn the_imgs_asked_about_are_the_ones_the_text_shows(pieces in prop::collection::vec(piece(), 0..24)) {
        let html = pieces.concat();
        let (asked, pictures) = asked(&html);
        prop_assert_eq!(&pictures, &(1..=u32::try_from(asked.len()).unwrap()).collect::<Vec<_>>(), "{}", html);
        prop_assert_eq!(asked.len(), mailcraft_html::quotable(&html).matches("<img").count(), "{}", html);
    }
}
