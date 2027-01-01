import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

import { MOST_ROWS, admitted, agent, allowed, report, rows } from "../src/check.js";
import { message } from "../src/mail.js";

const read = (path) => readFileSync(new URL(path, import.meta.url), "utf8");
const schema = JSON.parse(read("../../../crates/drawbar/telemetry.json"));
const edge = { browser: "chrome 141", os: "macos", country: "DE" };

const visit = {
  event: "visit",
  version: "0.9.1",
  navigation: "navigate",
  first_day: true,
  first_month: false,
  webusb: true,
  fits: true,
  referrer: "example.com",
  language: "de",
};

const panic = {
  event: "panic",
  version: "0.9.1",
  location: "crates/drawbar/src/app.rs:10:5",
  model: "Nord Electro 5D",
  firmware: "2.04",
};

const beacon = (...sent) => JSON.stringify(sent);

test("a visit is stored in field order, then its edge fields", () => {
  assert.deepEqual(rows(beacon(visit), schema, edge), [
    {
      indexes: ["visit"],
      blobs: ["0.9.1", "navigate", "1", "0", "1", "1", "example.com", "de", "chrome 141", "macos", "DE"],
    },
  ]);
});

test("a fault row carries no country", () => {
  const [point] = rows(beacon(panic), schema, edge);
  assert.deepEqual(point.blobs.slice(-2), ["chrome 141", "macos"]);
  assert.ok(!point.blobs.includes("DE"));
});

test("a row with a field its kind does not declare is dropped", () => {
  assert.deepEqual(rows(beacon({ ...panic, ip: "1.2.3.4" }), schema, edge), []);
});

test("a row missing a field is dropped", () => {
  const { firmware: _, ...short } = panic;
  assert.deepEqual(rows(beacon(short), schema, edge), []);
});

test("free text is dropped", () => {
  assert.deepEqual(rows(beacon({ ...panic, location: "my song \"Blue\"" }), schema, edge), []);
  assert.deepEqual(rows(beacon({ ...panic, model: "x".repeat(161) }), schema, edge), []);
});

test("a flag must be a boolean", () => {
  assert.deepEqual(rows(beacon({ ...visit, fits: "yes" }), schema, edge), []);
});

test("an unknown kind is dropped and the rest of the beacon kept", () => {
  const kept = rows(beacon({ event: "__proto__" }, { event: "click" }, panic), schema, edge);
  assert.equal(kept.length, 1);
  assert.deepEqual(kept[0].indexes, ["panic"]);
});

test("an oversized or malformed beacon stores nothing", () => {
  const many = Array.from({ length: MOST_ROWS + 1 }, () => panic);
  assert.deepEqual(rows(JSON.stringify(many), schema, edge), []);
  assert.deepEqual(rows("not json", schema, edge), []);
  assert.deepEqual(rows(JSON.stringify(panic), schema, edge), []);
});

const sent = {
  id: "abcdefgh23",
  kind: "problem",
  text: "The piano editor froze.",
  contact: "",
  version: "0.9.1",
  model: "",
  firmware: "",
  faults: "usb: lost",
  build: "",
  log: "",
};

test("a report is kept exactly as sent, with nothing added", () => {
  assert.deepEqual(report(JSON.stringify(sent)), sent);
});

test("a report is refused without text, with a bad id, or with an extra field", () => {
  assert.equal(report(JSON.stringify({ ...sent, text: "" })), null);
  assert.equal(report(JSON.stringify({ ...sent, id: "ABCDEFGH23" })), null);
  assert.equal(report(JSON.stringify({ ...sent, id: "abcdefghi1" })), null);
  assert.equal(report(JSON.stringify({ ...sent, ip: "1.2.3.4" })), null);
  assert.equal(report(JSON.stringify({ ...sent, text: "x".repeat(5_001) }), edge), null);
});

// The guide's feedback page with `text` and `contact` typed in and its form submitted.
// A report number is drawn from ten bytes counting up from `random`.
async function feedback(text, contact, random = 0) {
  const posts = [];
  const said = { textContent: "" };
  const send = { disabled: false };
  let submit = null;
  const form = {
    hidden: true,
    elements: { text: { value: text }, contact: { value: contact } },
    querySelector: (selector) => (selector === "button" ? send : said),
    addEventListener: (_, listener) => {
      submit = listener;
    },
    reset() {},
  };
  vm.runInNewContext(read("../../../docs/feedback.js"), {
    document: { getElementById: () => form },
    crypto: { getRandomValues: (bytes) => bytes.map((_, at) => random + at) },
    fetch: async (url, init) => {
      posts.push({ url, ...init });
      return { ok: true, status: 204 };
    },
  });
  await submit?.({ preventDefault() {} });
  return { posts, said: said.textContent };
}

test("the guide's feedback form sends a report the collector accepts", async () => {
  for (const random of [0, 10, 21]) {
    const { posts, said } = await feedback(
      "  The Wurli is too quiet.\n",
      " me@example.com ",
      random,
    );
    assert.equal(posts.length, 1);
    const [{ url, method, headers, body }] = posts;
    assert.equal(url, "https://t.drawbar.app/report");
    assert.equal(method, "POST");
    assert.equal(headers["content-type"], "text/plain");
    const kept = report(body);
    assert.ok(kept, `the collector refuses ${body}`);
    assert.deepEqual(
      { ...kept, id: "" },
      {
        id: "",
        kind: "feedback",
        text: "The Wurli is too quiet.",
        contact: "me@example.com",
        version: "guide",
        model: "",
        firmware: "",
        faults: "",
        build: "",
        log: "",
      },
    );
    assert.ok(said.includes(kept.id), `the page does not show the report's number: ${said}`);
  }
});

test("the guide's feedback form sends nothing with nothing written", async () => {
  const { posts } = await feedback("  \n", "");
  assert.deepEqual(posts, []);
});

test("a report's email is headed by its kind and number alone", () => {
  const mail = message({ ...sent, text: "froze\r\nBcc: someone@example.com" });
  assert.equal(mail.subject, "drawbar problem abcdefgh23");
  assert.deepEqual(mail.headers, { References: "<abcdefgh23@drawbar.app>" });
  assert.ok(mail.text.includes("froze\r\nBcc: someone@example.com"));
});

test("a contact address becomes the reply address, and other contact text does not", () => {
  assert.equal(message({ ...sent, contact: "pat@example.com" }).replyTo, "pat@example.com");
  for (const contact of ["", "Pat", "pat@example.com\r\nBcc: x@example.com", "a@b.c, d@e.f"]) {
    const mail = message({ ...sent, contact });
    assert.ok(!("replyTo" in mail), JSON.stringify(contact));
  }
});

test("a report's email lists its details, its text, and each attachment sent", () => {
  const text = message({ ...sent, contact: "Pat", log: "12:00 put Organ" }).text;
  assert.equal(
    text,
    "contact: Pat\nversion: 0.9.1\nmodel: none\nfirmware: none\n\n" +
      "The piano editor froze.\n\nrecent errors:\nusb: lost\n\nlog:\n12:00 put Organ",
  );
});

test("the user agent is reduced to a family, a major version and an os", () => {
  const cases = [
    [
      "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/141.0.0.0 Safari/537.36",
      { browser: "chrome 141", os: "macos" },
    ],
    [
      "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/141.0.0.0 Safari/537.36 Edg/141.0.0.0",
      { browser: "edge 141", os: "windows" },
    ],
    [
      "Mozilla/5.0 (X11; Linux x86_64; rv:143.0) Gecko/20100101 Firefox/143.0",
      { browser: "firefox 143", os: "linux" },
    ],
    [
      "Mozilla/5.0 (iPhone; CPU iPhone OS 18_6 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.6 Mobile/15E148 Safari/604.1",
      { browser: "safari 18", os: "ios" },
    ],
    [
      "Mozilla/5.0 (Linux; Android 15; Pixel 9) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/141.0.0.0 Mobile Safari/537.36",
      { browser: "chrome 141", os: "android" },
    ],
    [
      "Mozilla/5.0 (iPhone; CPU iPhone OS 18_6 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) CriOS/141.0.0.0 Mobile/15E148 Safari/604.1",
      { browser: "chrome 141", os: "ios" },
    ],
    ["", { browser: "other", os: "other" }],
  ];
  for (const [ua, expected] of cases) {
    assert.deepEqual(agent(ua), expected, ua);
  }
});

// The words in which the privacy page discloses each row and field. `every` covers the
// fields all rows carry. A new row or field needs words here and on the page.
const INSTRUMENT = { model: "your instrument's model", firmware: "firmware" };
const DISCLOSED = {
  every: {
    when: "Every count holds",
    fields: { version: "the drawbar version", browser: "your browser", os: "operating system" },
  },
  visit: {
    when: "**You open drawbar:**",
    fields: {
      navigation: "how the page was opened",
      first_day: "first visit today",
      first_month: "or this month",
      webusb: "your browser can connect an instrument",
      fits: "the window is large enough",
      referrer: "the website that linked to it",
      language: "your language",
      country: "country",
    },
  },
  start_failed: {
    when: "**drawbar can't load:**",
    fields: { step: "the step that failed", error: "the kind of error" },
  },
  panic: {
    when: "**drawbar crashes:**",
    fields: { location: "the place in drawbar's code", ...INSTRUMENT },
  },
  error: {
    when: "**Something else goes wrong, or you close the device list without choosing:**",
    fields: { domain: "the part of drawbar", kind: "the kind of error", ...INSTRUMENT },
  },
  op: {
    when: "**An action on the instrument fails, or one you asked for finishes:**",
    fields: {
      op: "the action",
      class: "the type of sound or setting",
      outcome: "the result",
      took: "how long it took",
      ...INSTRUMENT,
    },
  },
};

test("the privacy page describes every row and field", () => {
  const { every, ...kinds } = DISCLOSED;
  assert.deepEqual(Object.keys(kinds).sort(), Object.keys(schema).sort());
  for (const [kind, { fields, edge: added }] of Object.entries(schema)) {
    assert.deepEqual(
      Object.keys({ ...every.fields, ...kinds[kind].fields }).sort(),
      [...Object.keys(fields), ...added].sort(),
      `\`${kind}\` sends other fields than the page describes`,
    );
  }
  const parts = read("../../../docs/src/privacy.md")
    .split(/\n\n|\n(?=- )/)
    .map((part) => part.replace(/\s+/g, " "));
  for (const [kind, { when, fields }] of Object.entries(DISCLOSED)) {
    const part = parts.find((part) => part.includes(when));
    assert.ok(part, `the privacy page does not say when \`${kind}\` is sent`);
    for (const [name, words] of Object.entries(fields)) {
      assert.ok(part.includes(words), `the privacy page does not describe \`${name}\` of \`${kind}\``);
    }
  }
});

test("only drawbar.app is accepted, and a local run's own origin when it names one", () => {
  assert.ok(allowed("https://drawbar.app"));
  assert.ok(!allowed(null));
  assert.ok(!allowed("http://127.0.0.1:8080"));
  assert.ok(!allowed("https://fork.example"));
  assert.ok(allowed("http://127.0.0.1:8080", "http://127.0.0.1:8080"));
  assert.ok(!allowed("https://fork.example", "http://127.0.0.1:8080"));
  assert.ok(!allowed(null, null));
  assert.ok(!allowed("", ""));
});

test("a report may come with no origin, as the desktop app sends it, and rows may not", () => {
  assert.ok(admitted("/report", null));
  assert.ok(!admitted("/e", null));
  assert.ok(admitted("/e", "https://drawbar.app"));
  assert.ok(!admitted("/report", "https://fork.example"));
});
