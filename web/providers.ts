// Everything the dashboard knows about one agent harness lives here; the shared model,
// backend and page read it through providerAdapter and never name a provider.

export interface ProviderAdapter {
  label: string;
  color?: string;
  children: "lane.subagents" | "agent_timeline";
  childNoun?: string;
  graphChildren?: boolean;
  tagLanes?: boolean;
  modelPrefix?: string;
}

const PROVIDERS: Readonly<Record<string, Readonly<ProviderAdapter>>> = Object.freeze({
  claude: Object.freeze({ label: "Claude", color: "#c96442", children: "lane.subagents", modelPrefix: "claude-" }),
  codex: Object.freeze({
    label: "Codex", color: "#3fb0ac", children: "agent_timeline", childNoun: "Codex agent", graphChildren: true, tagLanes: true,
  }),
  pi: Object.freeze({ label: "Pi", children: "lane.subagents" }),
});

export const EXECUTION_PROVIDER_LABELS: Readonly<Record<string, string>> = Object.freeze({
  anthropic: "Anthropic",
  openai: "OpenAI",
  openrouter: "OpenRouter",
  "aws-bedrock": "Amazon Bedrock",
  bedrock: "Amazon Bedrock",
  "google-vertex": "Google Vertex AI",
  vertex: "Google Vertex AI",
  azure: "Microsoft Azure",
  "azure-openai": "Azure OpenAI",
  custom: "custom provider",
});

export function providerAdapter(id: string | null | undefined): Readonly<ProviderAdapter> | undefined {
  return id && Object.hasOwn(PROVIDERS, id) ? PROVIDERS[id] : undefined;
}

export function modelPrefixes(): string[] {
  return Object.values(PROVIDERS).map((adapter) => adapter.modelPrefix).filter((prefix): prefix is string => !!prefix);
}

export function providerIds(): string[] {
  return Object.keys(PROVIDERS);
}
