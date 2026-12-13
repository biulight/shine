import { describe, expect, onTestFinished, test } from "bun:test";
import { link, mkdtemp, mkdir, readdir, readFile, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import {
  expandImageInputs,
  outputPathFor,
  parseImageToolOptions,
  planImageTasks,
  runImageTool,
  writeFailureLog,
  type ImageFailure,
} from "./image-tools.ts";

const PNG_1X1 = Uint8Array.from(
  Buffer.from(
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=",
    "base64",
  ),
);

async function temporaryDirectory(): Promise<string> {
  const directory = await mkdtemp(join(tmpdir(), "shine-image-tools-"));
  onTestFinished(() => rm(directory, { recursive: true, force: true }));
  return directory;
}

describe("image tool options", () => {
  test("uses configured defaults and lets command arguments override them", () => {
    const defaults = parseImageToolOptions("resize", ["photo.jpg"], {
      IMAGE_QUALITY: "75",
      IMAGE_MAX_WIDTH: "1600",
      IMAGE_MAX_HEIGHT: "900",
    });
    expect(defaults).toMatchObject({ quality: 75, width: 1600, height: 900 });

    const overridden = parseImageToolOptions(
      "resize",
      ["--quality", "90", "--width", "800", "--height", "600", "photo.jpg"],
      {},
    );
    expect(overridden).toMatchObject({ quality: 90, width: 800, height: 600 });
  });

  test.each([
    ["compress", ["--width", "10", "photo.jpg"], "only valid for img-resize"],
    ["convert", ["photo.jpg"], "requires --format"],
    ["compress", ["--quality", "101", "photo.jpg"], "between 1 and 100"],
  ] as const)("%s rejects %j", (operation, args, error) => {
    expect(() => parseImageToolOptions(operation, args, {})).toThrow(error);
  });
});

describe("input discovery and output planning", () => {
  test("scans one directory level and ignores nested or unsupported entries", async () => {
    const directory = await temporaryDirectory();
    await writeFile(join(directory, "first.JPG"), PNG_1X1);
    await writeFile(join(directory, "notes.txt"), "not an image");
    await mkdir(join(directory, "nested"));
    await writeFile(join(directory, "nested", "second.png"), PNG_1X1);

    const expanded = await expandImageInputs([directory]);
    expect(expanded.files).toEqual([join(directory, "first.JPG")]);
    expect(expanded.failures).toEqual([]);
    expect(expanded.ignored).toBe(2);
  });

  test("derives safe names and rejects flattened output collisions", async () => {
    const output = resolve("output");
    const first = join(resolve("one"), "photo.jpg");
    const second = join(resolve("two"), "photo.jpg");
    const options = parseImageToolOptions(
      "compress",
      ["--output-dir", output, first, second],
      {},
    );
    expect(outputPathFor(join(resolve("one"), "photo.jpeg"), options)).toBe(
      join(output, "photo.compressed.jpg"),
    );
    const plan = await planImageTasks([first, second], options);
    expect(plan.tasks).toEqual([]);
    expect(plan.failures).toHaveLength(2);
  });

  test("never maps one converted image over another input", async () => {
    const directory = resolve("images");
    const webp = join(directory, "photo.webp");
    const jpeg = join(directory, "photo.jpg");
    const options = parseImageToolOptions(
      "convert",
      ["--format", "jpg", webp, jpeg],
      {},
    );
    const plan = await planImageTasks([webp, jpeg], options);
    expect(plan.tasks).toEqual([]);
    expect(plan.failures).toHaveLength(2);
    expect(plan.failures.every((failure) => failure.message.includes("multiple inputs map")))
      .toBe(true);
  });
});

async function writeImagePair(directory: string, jpegName: string) {
  const input = join(directory, "photo.png");
  const other = join(directory, jpegName);
  const original = await new Bun.Image(PNG_1X1).jpeg({ quality: 95 }).bytes();
  await writeFile(input, PNG_1X1);
  await writeFile(other, original);
  return { input, other, original };
}

function runCompress(directory: string, ...inputs: string[]) {
  return Bun.spawnSync({
    cmd: [process.execPath, join(import.meta.dir, "compress.ts"), ...inputs],
    cwd: directory,
  });
}

describe("image processing", () => {
  test("img-compress reports an overlong output name and writes the other image", async () => {
    const directory = await temporaryDirectory();
    const input = join(directory, "ok.png");
    const longInput = join(directory, "a".repeat(246) + ".png");
    await writeFile(input, PNG_1X1);
    await writeFile(longInput, PNG_1X1);

    const result = runCompress(directory, input, longInput);
    expect(result.exitCode).toBe(1);
    const errors = result.stderr.toString().trimEnd().split(/\r?\n/);
    expect(errors).toHaveLength(1);
    expect(errors[0]).toStartWith(`failed: ${longInput}: `);
    expect(result.stdout.toString().trimEnd()).toEndWith("summary: 1 written, 0 skipped, 1 failed");
    expect((await new Bun.Image(join(directory, "ok.compressed.png")).metadata()).format).toBe("png");
    expect(await readFile(longInput)).toEqual(Buffer.from(PNG_1X1));
  });

  test("img-compress --force protects a source whose own output cannot be planned", async () => {
    const directory = await temporaryDirectory();
    const stem = "a".repeat(239);
    const first = join(directory, `${stem}.png`);
    const second = join(directory, `${stem}.compressed.png`);
    await writeFile(first, PNG_1X1);
    await writeFile(second, PNG_1X1);

    const result = runCompress(directory, "--force", first, second);
    expect(result.exitCode).toBe(1);
    expect(result.stderr.toString()).toContain(`failed: ${first}: output would replace another input: ${second}`);
    expect(result.stderr.toString()).toContain(`failed: ${second}: `);
    expect(result.stdout.toString().trimEnd()).toEndWith("summary: 0 written, 0 skipped, 2 failed");
    expect(await readFile(second)).toEqual(Buffer.from(PNG_1X1));
  });

  test("img-compress publishes the complete 219-byte filename without leaving temporary files", async () => {
    const directory = await temporaryDirectory();
    const stem = "a".repeat(204);
    const input = `${stem}.png`;
    const output = `${stem}.compressed.png`;
    await writeFile(join(directory, input), PNG_1X1);

    const result = runCompress(directory, input);
    expect(result.exitCode).toBe(0);
    expect(result.stderr.toString()).toBe("");
    expect(Buffer.byteLength(output)).toBe(219);
    expect((await readdir(directory)).sort()).toEqual([input, output].sort());
    expect(await readFile(join(directory, input))).toEqual(Buffer.from(PNG_1X1));
    const image = new Bun.Image(join(directory, output));
    expect((await image.metadata()).format).toBe("png");
    const jpeg = await image.jpeg().bytes();
    expect(await new Bun.Image(jpeg).metadata()).toMatchObject({ format: "jpeg", width: 1, height: 1 });
  });

  test.each([
    ["JPEG", 0],
    ["PNG", 1],
  ] as const)("forced in-place conversion preserves a .JPG containing %s", async (format, exitCode) => {
    const directory = await temporaryDirectory();
    const input = join(directory, "photo.JPG");
    const original = format === "JPEG" ? await new Bun.Image(PNG_1X1).jpeg().bytes() : PNG_1X1;
    await writeFile(input, original);
    expect(await runImageTool("convert", ["--format", "jpg", "--force", input])).toBe(exitCode);
    expect(await readFile(input)).toEqual(Buffer.from(original));
  });

  test("preserves every input when a forced conversion targets a case alias", async () => {
    const directory = await temporaryDirectory();
    const { input, other, original } = await writeImagePair(directory, "PHOTO.JPG");
    expect(await runImageTool("convert", ["--format", "jpg", "--quality", "10", "--force", input, other])).toBe(1);
    expect(await readFile(input)).toEqual(Buffer.from(PNG_1X1));
    expect(await readFile(other)).toEqual(Buffer.from(original));
  });

  test("rejects Unicode-equivalent output names before writing either image", async () => {
    const directory = await temporaryDirectory();
    const first = join(directory, "unicode-\u00e9.png");
    const second = join(directory, "unicode-e\u0301.webp");
    await writeFile(first, PNG_1X1);
    const webp = await new Bun.Image(PNG_1X1).webp().bytes();
    await writeFile(second, webp);
    expect(await runImageTool("convert", ["--format", "jpg", "--force", first, second])).toBe(1);
    expect(await Bun.file(join(directory, "unicode-\u00e9.jpg")).exists()).toBe(false);
    expect(await Bun.file(join(directory, "unicode-e\u0301.jpg")).exists()).toBe(false);
  });

  test("preserves inputs when output reaches a hard-link alias", async () => {
    const directory = await temporaryDirectory();
    const { input, other, original } = await writeImagePair(directory, "original.jpg");
    await link(other, join(directory, "photo.jpg"));
    expect(await runImageTool("convert", ["--format", "jpg", "--force", input, other])).toBe(1);
    expect(await readFile(join(directory, "photo.jpg"))).toEqual(Buffer.from(original));
    expect(await readFile(other)).toEqual(Buffer.from(original));
  });

  test.skipIf(process.platform === "win32")("rejects outputs through a directory alias of an input", async () => {
    const directory = await temporaryDirectory();
    const alias = `${directory}-alias`;
    onTestFinished(() => rm(alias, { force: true }));
    await symlink(directory, alias);
    const { input, other, original } = await writeImagePair(directory, "photo.jpg");
    expect(await runImageTool("convert", ["--format", "jpg", "--output-dir", alias, "--force", input, other])).toBe(1);
    expect(await readFile(other)).toEqual(Buffer.from(original));
  });

  test("converts an image and refuses to replace it without --force", async () => {
    const directory = await temporaryDirectory();
    const output = join(directory, "out");
    const input = join(directory, "pixel.png");
    await writeFile(input, PNG_1X1);

    const options = ["--format", "webp", "--output-dir", output];
    expect(await runImageTool("convert", [...options, input])).toBe(0);
    const converted = join(output, "pixel.webp");
    expect((await new Bun.Image(converted).metadata()).format).toBe("webp");
    const firstBytes = await readFile(converted);

    expect(await runImageTool("convert", [...options, input])).toBe(1);
    expect(await readFile(converted)).toEqual(firstBytes);

    expect(await runImageTool("convert", [...options, "--force", input])).toBe(0);
  });

  test("skips resizing an image already inside the configured bounds", async () => {
    const directory = await temporaryDirectory();
    const input = join(directory, "pixel.png");
    await writeFile(input, PNG_1X1);
    expect(
      await runImageTool("resize", ["--width", "10", "--height", "10", input]),
    ).toBe(0);
    expect(await Bun.file(join(directory, "pixel.resized.png")).exists()).toBe(false);
  });
});

test("writes a complete failure log only after twenty failures", async () => {
  const directory = await temporaryDirectory();
  const failures: ImageFailure[] = Array.from({ length: 21 }, (_, index) => ({
    input: `/input/${index}.jpg`,
    message: `failure ${index}`,
  }));
  expect(await writeFailureLog(failures.slice(0, 20), directory)).toBeUndefined();
  const log = await writeFailureLog(
    failures,
    directory,
    new Date("2026-08-23T12:34:56Z"),
  );
  expect(log).toBe(join(directory, "image-tools-errors-20260823-123456Z.log"));
  expect(await readFile(log!, "utf8")).toContain("/input/20.jpg: failure 20");
});
