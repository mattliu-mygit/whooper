import { highlightCode, type CodeToken, type DiffTokens, type FileDiffMetadata } from "solid-ditto";
import { languageOf, scanFile, type Scan } from "../regions";

/**
 * What a Diff's onTokens hands over for `file`, made as Pierre makes it: each hunk's old and new side
 * highlighted as one piece of code, with scopes, each line's tokens by its line number.
 */
export async function diffTokensOf(file: FileDiffMetadata, language: string): Promise<DiffTokens> {
  const tokens = { language, new: new Map<number, CodeToken[]>(), old: new Map<number, CodeToken[]>() };
  const clean = (text: string | undefined) => (text ?? "").replace(/\r?\n$/, "");
  for (const hunk of file.hunks) {
    const olds: string[] = [];
    const news: string[] = [];
    for (const part of hunk.hunkContent) {
      const context = part.type === "context";
      for (let i = 0; i < (context ? part.lines : part.deletions); i += 1) olds.push(clean(file.deletionLines[part.deletionLineIndex + i]));
      for (let i = 0; i < (context ? part.lines : part.additions); i += 1) news.push(clean(file.additionLines[part.additionLineIndex + i]));
    }
    for (const [lines, first, into] of [[olds, hunk.deletionStart, tokens.old], [news, hunk.additionStart, tokens.new]] as const) {
      if (lines.length === 0) continue;
      const highlighted = (await highlightCode(lines.join("\n"), language, { scopes: true })) ?? [];
      lines.forEach((_, index) => into.set(first + index, highlighted[index] ?? []));
    }
  }
  return tokens;
}

/** scanFile of `file` with the tokens a Diff would hand over for it, which hold every line. */
export async function scanOf(file: FileDiffMetadata, path: string): Promise<Scan | null> {
  const scan = await scanFile(file, path, await diffTokensOf(file, languageOf(path) ?? "text"));
  if (scan === undefined) throw new Error(`the tokens lack a line of ${path}`);
  return scan;
}
