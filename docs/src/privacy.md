# Privacy

Your sounds, tags, folders and edits stay in the library you chose. In the browser,
drawbar sends anonymous counts unless you turn them off. On the desktop, it sends only
the reports you submit.

## Anonymous usage and error counts

To turn off counts at drawbar.app, uncheck **Help ▸ Share anonymous usage**.
drawbar also honors Do Not Track and Global Privacy Control. To count return visits
it keeps the date of your last visit in your browser; turning sharing off deletes it.

Counts show which problems to fix and which instruments and languages to support. They
contain no filenames, sounds, email addresses or personal identifiers. Nothing links
one visit to an error or another visit. Rows are kept for three months; totals may be
kept longer.

## Reports you send

Reports are sent only when you choose **Send**. The form works even when usage sharing
is off. A report holds:

- what you write, the drawbar version, and your email address if you give one;
- if selected: recent errors, the build and connected instrument, and the activity log,
  which names your files. A problem report starts with all three, feedback with none;
- after a desktop crash, if selected: the error, which can name a file, where it
  happened, and the version, processor and system. Log entries go with it only while
  the activity log is selected.

This guide's [feedback form](feedback.md) sends what you write, your email address if
you give one, and a note that it came from the guide.

Reports are emailed privately to drawbar's developer and deleted after 90 days. To see
yours, have it deleted sooner, or ask about privacy, write to John Moore at
[contact@drawbar.app](mailto:contact@drawbar.app) with the report number or your email
address.

## What stays in your browser

- Your library, drafts and recovery copies of instrument slots. Drafts and recovery
  copies stay here even when you work from a folder on disk.
- References to folders you've opened.
- Settings.

Clearing browser storage can delete your work.
[Keep a copy of your library](drawbar/folders.md#keeping-a-copy-in-the-browser).

## Fields in an anonymous count

Every row includes the drawbar `version`.

| Row | Sent when | Fields |
|---|---|---|
| `visit` | drawbar opens | `navigation` (a new page or a reload), `first_day` and `first_month` (whether this browser has visited today or this month), `webusb` (whether the browser can connect an instrument), `fits` (whether the window is large enough), `referrer` (the website that linked here, without the page), `language` (the browser's language, such as `de`) |
| `start_failed` | drawbar could not load | `step` (downloading or starting, or the browser lacking what drawbar needs), `error` (the kind of error, such as `TypeError`, or `WebGL` when the browser cannot provide it) |
| `panic` | drawbar crashed | `location` (the line of drawbar's code that crashed), `model` and `firmware` of the connected instrument |
| `error` | something went wrong outside an instrument operation, or you closed the browser's device list without choosing a device | `domain` (such as `usb`, `audio` or `library`), `kind` (such as `lost`, or the step at which connecting stopped), `model`, `firmware` |
| `op` | an instrument operation failed, or one you asked for finished | `op` (such as `put`), `class` (programs, samples and so on, by name), `outcome` (`ok` or the kind of failure), `took` (under one second, ten seconds, a minute, or longer), `model`, `firmware` |

The server reads your browser's user agent to add `browser` (such as
`chrome 141`) and `os` (such as `macos`), then discards the user agent. It
adds `country` from the network to `visit` rows, to prioritize
translations. It does not store IP addresses or keep server logs.

## Who else is involved

[Cloudflare](https://www.cloudflare.com/) receives both and stores the counts.
Reports are delivered by email to [Fastmail](https://www.fastmail.com/), which holds
them. Both act for us under their data processing terms. Nothing is sold or shared with
anyone else.

If you are in the European Union or the United Kingdom and are not satisfied with our
answer, you may complain to your data protection authority.
