# Reviewing a Purview .pst export offline

These tools review mail exported from Microsoft Purview on this Mac, with no network access.

- Two unrelated readers check each other: readpst (libpst) and MailCraft's importer.
- Every original file is hashed and kept read-only.
- Every step goes into a custody log.

## Once per case

1. **Create and mount an encrypted volume.** Run these in Terminal.app; it asks for the password.
   ```sh
   diskutil image create blank --encrypt --fs APFS --size 500G --volumeName MEAS-Case ~/Cases/MEAS-incident.sparsebundle
   open ~/Cases/MEAS-incident.sparsebundle
   ```
2. **Set up the case folder:** `ledo/case/case-init.sh /Volumes/MEAS-Case`
3. **Block the case tools in LuLu.** Add two rules, both **Block**, with endpoint and port left blank:
   - `/Volumes/MEAS-Case/tools/MailCraft Case.app`
   - `/Volumes/MEAS-Case/tools/mailcraft-cli`

   They then can't reach anything: no tracking image can load, and nothing can leave.
4. *(Optional)* **Open `.eml` files in MailCraft Case:** Finder › Get Info on any `.eml` › Open with › MailCraft Case › Change All…

## Each export

1. **Download the export and its summary report from Purview.** Keep the summary in `evidence/` too.
2. **Take in the files:** `/Volumes/MEAS-Case/tools/intake.sh /Volumes/MEAS-Case ~/Downloads/<export>/*.pst`
3. **Read `log/<name>-crosscheck.txt`.**
   - "ALL FOLDERS AGREE" means both readers saw the same items in every folder.
   - Any row marked DIFFER needs a look before you rely on either reader. MailCraft's report gives a reason for everything it left out.
4. **Review in `review/<name>-review.xlsx`** (Numbers or Excel).
   - One row per message; the **open** link shows the message.
   - Fill in Relevant, Tag, Notes, Reviewed by and Reviewed on.
   - Attachment names and SHA-256 hashes are on their own sheet. Don't open attachments on this Mac.
5. **Read and search in MailCraft Case** (`tools/MailCraft Case.app`).
   - The export is in a local folder named after the `.pst` file.
   - Search like `from:someone has:attachment`.
   - Remote pictures stay blocked.
6. **Delete everything when the case closes,** as the case owner's legal or retention instructions say: eject the volume, then delete the `.sparsebundle`.

## What lives where

| Folder | Holds |
|---|---|
| `evidence/` | the original `.pst` files (read-only), `SHA256SUMS`, Purview's export summary |
| `export/<name>/` | readpst's `.eml` per message, read-only |
| `review/` | review spreadsheets and cross-check tables |
| `log/` | `custody.log` (who did what, when, with which hash), `tools.txt` (tool versions and hashes), the readers' reports |
| `mailcraft/home/` | MailCraft Case's own settings and mailbox; the owner's MailCraft never sees it |
| `tools/` | MailCraft Case.app, mailcraft-cli and these scripts, as used for this case |

## AI-assisted triage

MailCraft has an MCP server, so an agent can search and read the case mailbox: `tools/mailcraft-cli mcp`, run headless with `HOME=/Volumes/MEAS-Case/mailcraft/home`.

Everything the agent reads leaves this Mac and goes to the AI provider. Get the case owner's written approval before pointing any AI tool at the evidence.
