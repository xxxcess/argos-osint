import test from "node:test";
import assert from "node:assert/strict";
import { existsSync, lstatSync, readdirSync, readFileSync, realpathSync, statSync } from "node:fs";
import { join } from "node:path";
import { ROOT } from "../../scripts/release_check.mjs";

test("every .opencode/skills/<name>/SKILL.md link in AGENTS.md has a valid .agents/skills mirror", () => {
  const agentsDoc = readFileSync(join(ROOT, "AGENTS.md"), "utf8");
  const matches = [...agentsDoc.matchAll(/\.opencode\/skills\/([^/\s)]+)\/SKILL\.md/g)];
  const skillNames = [...new Set(matches.map(match => match[1]))];
  assert.ok(skillNames.length > 0, "expected AGENTS.md to reference at least one .opencode/skills/*/SKILL.md");

  for (const name of skillNames) {
    const sourceSkill = join(ROOT, ".opencode", "skills", name, "SKILL.md");
    const mirrorDir = join(ROOT, ".agents", "skills", name);
    const mirrorSkill = join(mirrorDir, "SKILL.md");

    assert.equal(existsSync(sourceSkill), true, `missing source skill ${sourceSkill}`);
    assert.equal(existsSync(mirrorSkill), true, `missing .agents/skills mirror for ${name} referenced in AGENTS.md`);
    assert.equal(statSync(mirrorSkill).isFile(), true, `expected ${mirrorSkill} to resolve to a file`);
    assert.equal(
      realpathSync(mirrorSkill),
      realpathSync(sourceSkill),
      `expected .agents/skills/${name}/SKILL.md to resolve to .opencode/skills/${name}/SKILL.md`,
    );
  }
});

test("no symlink in .agents/skills is broken", () => {
  const skillsDir = join(ROOT, ".agents", "skills");
  const entries = readdirSync(skillsDir);
  assert.ok(entries.length > 0, "expected .agents/skills to contain skill entries");

  for (const entry of entries) {
    const entryPath = join(skillsDir, entry);
    const linkStat = lstatSync(entryPath);
    if (linkStat.isSymbolicLink()) {
      assert.doesNotThrow(
        () => statSync(entryPath),
        `broken symlink in .agents/skills: ${entry}`,
      );
      assert.equal(
        statSync(entryPath).isDirectory(),
        true,
        `expected symlink .agents/skills/${entry} to target a directory`,
      );
      const skillFile = join(entryPath, "SKILL.md");
      assert.equal(
        existsSync(skillFile),
        true,
        `expected symlinked skill .agents/skills/${entry} to contain SKILL.md`,
      );
    }
  }
});

test("every skill in .agents/skills has valid YAML frontmatter with name and description", () => {
  const skillsDir = join(ROOT, ".agents", "skills");
  for (const entry of readdirSync(skillsDir)) {
    const skillFile = join(skillsDir, entry, "SKILL.md");
    if (!existsSync(skillFile)) continue;
    const text = readFileSync(skillFile, "utf8");
    const match = text.match(/^---\r?\n([\s\S]*?)\r?\n---/);
    assert.ok(match, `.agents/skills/${entry}/SKILL.md is missing YAML frontmatter`);
    assert.match(match[1], /^name:\s+\S+/m, `.agents/skills/${entry}/SKILL.md frontmatter missing name`);
    assert.match(match[1], /^description:\s+\S+/m, `.agents/skills/${entry}/SKILL.md frontmatter missing description`);
  }
});
