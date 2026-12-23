import { spawn } from "node:child_process";
import { once } from "node:events";
import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";

function reviewArgs(input: string): string[] {
	if (!input.trim()) return ["-r", "@"];
	const args: string[] = [];
	for (const match of input.matchAll(/"([^"]*)"|'([^']*)'|(\S+)/g)) {
		args.push(match[1] ?? match[2] ?? match[3]);
	}
	return args;
}

async function runHunk(args: string[], cwd: string): Promise<string> {
	const child = spawn("hunk", args, { cwd, stdio: ["inherit", "pipe", "pipe"] });
	let stdout = "";
	let stderr = "";
	child.stdout.setEncoding("utf8").on("data", (text) => { stdout += text; });
	child.stderr.setEncoding("utf8").on("data", (text) => { stderr += text; });
	const [code, signal] = await once(child, "close");
	if (code !== 0) {
		throw new Error(stderr.trim() || `hunk exited with ${signal ?? `status ${code}`}`);
	}
	return stdout.replace(/\n$/, "");
}

export default function (pi: ExtensionAPI) {
	pi.registerCommand("review", {
		description: "Review changes or a GitHub PR in hunk and load comments into the editor",
		handler: async (args, ctx) => {
			if (ctx.mode !== "tui") {
				ctx.ui.notify("/review requires interactive mode.", "error");
				return;
			}

			const result = await ctx.ui.custom<string | Error>((tui, _theme, _keys, done) => {
				tui.stop();
				void runHunk(reviewArgs(args), ctx.cwd)
					.finally(() => {
						tui.start();
						tui.requestRender(true);
					})
					.then(done, done);
				return { render: () => [], invalidate: () => {} };
			});

			if (result instanceof Error) {
				ctx.ui.notify(result.message, "error");
				return;
			}
			if (!result.startsWith("## ")) {
				ctx.ui.notify(result || "No review comments.", "info");
				return;
			}

			const draft = ctx.ui.getEditorText();
			ctx.ui.setEditorText(draft.trim() ? `${draft.replace(/\n$/, "")}\n\n${result}` : result);
			ctx.ui.notify("Loaded review comments into the editor.", "info");
		},
	});
}
