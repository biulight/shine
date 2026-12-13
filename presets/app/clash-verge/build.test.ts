import { describe, expect, mock, onTestFinished, spyOn, test } from "bun:test";
import fs, { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";

import {
  closeConnections,
  installPayload,
  providerRefreshUrl,
  refreshProviders,
  renderPayload,
  resolveBoundFiles,
  syncPayload,
} from "./build";

function tempDir(): string {
  const dir = mkdtempSync(join(tmpdir(), "shine-clash-verge-"));
  onTestFinished(() => rmSync(dir, { recursive: true, force: true }));
  return dir;
}

function writeYamlFixture(name: string, contents: string, dir = tempDir()): string {
  const file = join(dir, name);
  writeFileSync(file, contents);
  return file;
}

function profilesFixture(file = "merge.yaml"): string {
  return `current: remote-id
items:
  - { uid: merge-id, type: merge, file: ${file} }
  - { uid: rules-id, type: rules, file: rules.yaml }
  - { uid: proxies-id, type: proxies, file: proxies.yaml }
  - { uid: groups-id, type: groups, file: groups.yaml }
  - uid: remote-id
    type: remote
    file: subscription.yaml
    option:
      merge: merge-id
      rules: rules-id
      proxies: proxies-id
      groups: groups-id
`;
}

describe("resolveBoundFiles", () => {
  test("resolves every enhancement bound to the active subscription", () => {
    const dir = tempDir();
    const profiles = writeYamlFixture("profiles.yaml", profilesFixture(), dir);

    expect(resolveBoundFiles(profiles)).toEqual({
      subscription: join(dir, "profiles", "subscription.yaml"),
      merge: join(dir, "profiles", "merge.yaml"),
      rules: join(dir, "profiles", "rules.yaml"),
      proxies: join(dir, "profiles", "proxies.yaml"),
      groups: join(dir, "profiles", "groups.yaml"),
    });
  });

  test("does not fall back to global enhancements when a binding is absent", () => {
    const profiles = writeYamlFixture("profiles.yaml", profilesFixture().replace("      rules: rules-id\n", ""));
    expect(resolveBoundFiles(profiles)).toBeNull();
  });

  test("rejects a bound filename outside the profiles directory", () => {
    const profiles = writeYamlFixture("profiles.yaml", profilesFixture("../profiles.yaml"));
    expect(resolveBoundFiles(profiles)).toBeNull();
  });
});

test("renderPayload splits the composite source into CVR 2.x editor documents", () => {
  const source = writeYamlFixture(
    "merge.yaml",
    `proxies:
  - { name: LAN-SOCKS, type: socks5, server: 127.0.0.1, port: 1080 }
proxy-groups:
  - { name: Local, type: select, proxies: [DIRECT] }
rule-providers:
  lan: { type: http, url: https://example.test/lan.list }
prepend-rules:
  - RULE-SET,lan,Local
`,
  );

  const rendered = renderPayload(source);
  expect(rendered.providers).toEqual(["lan"]);
  expect(Bun.YAML.parse(rendered.payload.merge)).toEqual({
    "rule-providers": { lan: { type: "http", url: "https://example.test/lan.list" } },
  });
  expect(Bun.YAML.parse(rendered.payload.rules)).toEqual({
    prepend: ["RULE-SET,lan,Local"],
    append: [],
    delete: [],
  });
  expect((Bun.YAML.parse(rendered.payload.proxies) as { prepend: unknown[] }).prepend).toHaveLength(1);
  expect((Bun.YAML.parse(rendered.payload.groups) as { prepend: unknown[] }).prepend).toHaveLength(1);
});

test("renderPayload derives arbitrary provider names from the composite source", () => {
  const source = writeYamlFixture(
    "merge.yaml",
    `rule-providers:
  renamed-provider: { type: file, path: ./renamed.list }
  office / lab: { type: http, url: https://example.test/office.list }
`,
  );

  expect(renderPayload(source).providers).toEqual(["renamed-provider", "office / lab"]);
});

test("HTTP mode remains remote and does not reference built-in local files", () => {
  const source = writeYamlFixture(
    "merge.yaml",
    `rule-providers:
  lan:
    type: http
    proxy: DIRECT
    behavior: classical
    format: text
    interval: 86400
    url: https://rules.example.com/lan.list
    path: ./ruleset/shine-remote-lan.list
`,
  );

  const merge = Bun.YAML.parse(renderPayload(source).payload.merge) as {
    "rule-providers": Record<string, Record<string, unknown>>;
  };
  expect(merge["rule-providers"].lan).toEqual({
    type: "http",
    proxy: "DIRECT",
    behavior: "classical",
    format: "text",
    interval: 86400,
    url: "https://rules.example.com/lan.list",
    path: "./ruleset/shine-remote-lan.list",
  });
});

test("renderPayload treats missing, null, or empty rule-providers as empty", () => {
  const dir = tempDir();
  for (const [file, contents] of [
    ["missing.yaml", "dns: {}\n"],
    ["null.yaml", "rule-providers: null\n"],
    ["empty.yaml", "rule-providers: {}\n"],
  ] as const) {
    expect(renderPayload(writeYamlFixture(file, contents, dir)).providers).toEqual([]);
  }
});

test.each(["[]", "provider-name"])("renderPayload rejects non-mapping rule-providers: %s", (value) => {
  const source = writeYamlFixture("merge.yaml", `rule-providers: ${value}\n`);

  expect(() => renderPayload(source)).toThrow("'rule-providers' must be a YAML mapping");
});

test("providerRefreshUrl encodes provider names as one path segment", () => {
  expect(providerRefreshUrl("http://127.0.0.1:9090", "office / lab")).toBe(
    "http://127.0.0.1:9090/providers/rules/office%20%2F%20lab",
  );
});

test("refreshProviders skips an empty provider set", async () => {
  expect(await refreshProviders([])).toBe("skipped");
});

const controller = "http://127.0.0.1:9097";
const authorization = { Authorization: "Bearer controller-secret" };

test("refreshProviders authenticates and reports partial controller failure", async () => {
  const fetcher = mock(async (input: string, _init: RequestInit) =>
    new Response(null, { status: input.endsWith("/lan") ? 204 : 401 })
  );
  const result = await refreshProviders(["lan", "office"], fetcher, controller + "/", "controller-secret");

  expect(result).toBe("failed");
  const put = { method: "PUT", headers: authorization };
  expect(fetcher.mock.calls).toEqual([
    [controller + "/providers/rules/lan", put],
    [controller + "/providers/rules/office", put],
  ]);
});

test.each([
  [204, "controller-secret", authorization, "closed"],
  [401, "", {}, "failed"],
] as const)("closeConnections sends DELETE and handles HTTP %i", async (status, token, headers, expected) => {
  const fetcher = mock(async (_input: string, _init: RequestInit) => new Response(null, { status }));
  expect(await closeConnections(controller, token, fetcher)).toBe(expected);
  expect(fetcher.mock.calls).toEqual([[controller + "/connections", { method: "DELETE", headers }]]);
});

function bindingFixture(merge: string) {
  const dir = tempDir();
  const targetDir = join(dir, "profiles");
  mkdirSync(targetDir);
  const profiles = writeYamlFixture("profiles.yaml", profilesFixture(), dir);
  const targets = resolveBoundFiles(profiles)!;
  writeYamlFixture("subscription.yaml", "# Original subscription\r\nproxies: []\r\n", targetDir);
  const editor = "prepend: []\nappend: []\ndelete: []\n";
  return { profiles, targetDir, targets, payload: { merge, rules: editor, proxies: editor, groups: editor } };
}

test("installPayload is idempotent and marks every managed copy", () => {
  const { targets, payload } = bindingFixture("{}\n");

  expect(installPayload(payload, targets)).toBe("changed");
  for (const kind of Object.keys(payload) as (keyof typeof payload)[]) {
    const target = targets[kind];
    expect(readFileSync(target, "utf8")).toStartWith(
      `# Managed by shine (app/clash-verge, ${kind}).`,
    );
  }
  // CVR rewrites comments/formatting on save; semantic equality must remain current.
  writeFileSync(targets.rules, "delete: []\n# rewritten by CVR\nappend: []\nprepend: []\n");
  expect(installPayload(payload, targets)).toBe("current");
});

function snapshot(dir: string) {
  return Object.fromEntries(fs.readdirSync(dir).map((name) => {
    const path = join(dir, name);
    const stat = fs.lstatSync(path);
    const data = stat.isSymbolicLink() ? fs.readlinkSync(path) : stat.isFile() ? readFileSync(path) : null;
    return [name, { data, ino: stat.ino }];
  }));
}

function existingBindings() {
  const fixture = bindingFixture("mixed-port: 7890\n");
  const { targets } = fixture;
  for (const path of [targets.merge, targets.rules, targets.proxies, targets.groups]) {
    writeFileSync(path, `# ${path}\r\nold: true\r\n`);
  }
  return fixture;
}

async function expectUnchanged(fixture: ReturnType<typeof bindingFixture>, error: RegExp) {
  const { profiles, targetDir, payload, targets } = fixture;
  const before = snapshot(targetDir);
  const index = readFileSync(profiles);
  const fetcher = mock(async () => new Response(null, { status: 204 }));
  await expect(syncPayload(payload, ["lan"], targets, fetcher, controller, "")).rejects.toThrow(error);
  expect(fetcher).not.toHaveBeenCalled();
  expect(snapshot(targetDir)).toEqual(before);
  expect(readFileSync(profiles)).toEqual(index);
}

test("updates existing editors, creates missing ones and only refreshes on the next apply", async () => {
  const { targets, payload } = existingBindings();
  const original = readFileSync(targets.subscription);
  fs.unlinkSync(targets.rules);
  const fetcher = mock(async () => new Response(null, { status: 204 }));
  expect(await syncPayload(payload, ["lan"], targets, fetcher, controller)).toBe("bindings-updated");
  expect(fetcher).not.toHaveBeenCalled();
  expect(readFileSync(targets.merge, "utf8")).toContain("mixed-port: 7890");
  expect(readFileSync(targets.rules, "utf8")).toContain("prepend: []");
  expect(await syncPayload(payload, ["lan"], targets, fetcher, controller)).toBe("refreshed");
  expect(fetcher).toHaveBeenCalledTimes(2);
  expect(readFileSync(targets.subscription)).toEqual(original);
});

test.each(["subscription.yaml", "rules.yaml"])("rejects a last editor bound to %s", async (file) => {
  const fixture = existingBindings();
  writeFileSync(fixture.profiles, profilesFixture().replace("file: groups.yaml", `file: ${file}`));
  fixture.targets = resolveBoundFiles(fixture.profiles)!;
  await expectUnchanged(fixture, /conflict/);
});

test("rejects duplicate names even when neither editor exists", async () => {
  const fixture = bindingFixture("{}");
  fixture.targets.groups = fixture.targets.merge;
  await expectUnchanged(fixture, /conflict/);
});

test("the artifact exits with a diagnostic when an editor names the subscription", () => {
  const { profiles, targetDir } = existingBindings();
  writeFileSync(profiles, profilesFixture("subscription.yaml"));
  const before = snapshot(targetDir);
  const result = Bun.spawnSync([process.execPath, "--no-install", "--no-env-file", join(import.meta.dir, "build.ts")], {
    cwd: targetDir,
    env: { ...Bun.env, SHINE_CONFIG_DIR: join(targetDir, ".shine"), CLASH_PROFILES_FILE: profiles,
      SHINE_APP_OVERLAY_DIR: "", CLASH_CONTROLLER_URL: "", CLASH_CONTROLLER_TOKEN: "" },
  });
  expect(result.exitCode).toBe(1);
  expect(result.stderr.toString()).toContain("conflicting subscription or editor file");
  expect(snapshot(targetDir)).toEqual(before);
});

test.each(["subscription", "merge"] as const)("rejects a hard link to %s", async (kind) => {
  const fixture = existingBindings();
  fs.unlinkSync(fixture.targets.groups);
  fs.linkSync(fixture.targets[kind], fixture.targets.groups);
  await expectUnchanged(fixture, /conflict/);
});

test.skipIf(process.platform === "win32")("rejects subscription symlinks and dangling editor links", async () => {
  const fixture = bindingFixture("{}");
  const { groups, subscription } = fixture.targets;
  for (const destination of [subscription, subscription + ".missing"]) {
    fs.symlinkSync(destination, groups);
    await expectUnchanged(fixture, /link|regular file|conflict/);
    fs.unlinkSync(groups);
  }
});

test("rejects a directory in the last slot before creating any missing files", async () => {
  const fixture = bindingFixture("{}");
  mkdirSync(fixture.targets.groups);
  await expectUnchanged(fixture, /regular file/);
});

test("a read-only final editor prevents all writes", async () => {
  const fixture = existingBindings();
  fs.chmodSync(fixture.targets.groups, 0o444);
  try {
    await expectUnchanged(fixture, /read-only|EACCES|EPERM/);
  } finally {
    fs.chmodSync(fixture.targets.groups, 0o644);
  }
});

test.each([false, true])("partial write recovery continues even on a restore error (%s)", async (failRestore) => {
  const fixture = existingBindings();
  fs.unlinkSync(fixture.targets.rules);
  writeFileSync(fixture.targets.merge, Buffer.from([0xff, 0, 0x0d, 0x0a]));
  const truncate = fs.ftruncateSync;
  let calls = 0;
  const spy = spyOn(fs, "ftruncateSync").mockImplementation((fd, length) => {
    if (++calls === 3) throw new Error("simulated write failure");
    truncate(fd, length);
    // Report an error after restoring the first file. The other edits still need recovery.
    if (failRestore && calls === 4) throw new Error("simulated restore error");
  });
  try {
    await expectUnchanged(fixture, failRestore
      ? /simulated write failure.*Recovery failed.*merge.yaml.*simulated restore error/
      : /simulated write failure$/);
  } finally {
    spy.mockRestore();
  }
});

test.each([
  { current: true, provider: "lan", result: "refreshed", paths: ["/providers/rules/lan", "/connections"] },
  { current: false, provider: "new-provider", result: "bindings-updated", paths: [] },
])("syncPayload returns $result for $provider", async ({ current, provider, result, paths }) => {
  const { targets, payload } = bindingFixture("rule-providers: {}\n");
  if (current) expect(installPayload(payload, targets)).toBe("changed");
  const fetcher = mock(async (_input: string) => new Response(null, { status: 204 }));

  expect(await syncPayload(payload, [provider], targets, fetcher, controller, "")).toBe(result);
  expect(fetcher.mock.calls.map(([url]) => url)).toEqual(paths.map((path) => controller + path));
});

test("the example exposes the composite source keys", () => {
  const example = readFileSync(join(import.meta.dir, "merge.yaml"), "utf8");
  expect(example).toContain("# proxies:");
  expect(example).toContain("# proxy-groups:");
  expect(example).toContain("# prepend-rules:");
  expect(example).toContain("name: LAN Network, type: select");
  expect(example).toContain("name: LAN PROXY, type: select");
  expect(example).toContain("type: file, behavior: classical, format: text");
  for (const name of ["lan.list", "lan-socks.list", "other-direct.list"]) {
    expect(readFileSync(join(import.meta.dir, "rules", name), "utf8")).toStartWith("#");
    expect(example).toContain(`./ruleset/shine-source/${name}`);
  }
  expect(example).toContain("http://127.0.0.1:8080/rules/lan.list");
  expect(example).toContain("https://rules.example.com/surge/lan.list");
  expect(example).toContain('"+.corp.example": 192.0.2.53');
  expect(example.match(/^#   (?:lan|lan-socks|other-direct):.*proxy: DIRECT/gm)).toHaveLength(6);
  expect(example).not.toContain("exclude-filter:");
  expect(example).not.toContain("surge.biulight.internal");
});
