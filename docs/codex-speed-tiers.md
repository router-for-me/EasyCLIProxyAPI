# Codex model speeds

Apply the managed Codex configuration or use **Refresh Model Catalogs** on the home page after changing accounts. Restart Codex if it has already loaded the old catalog. Choose a speed in Codex separately from reasoning effort: Fast requests `service_tier: priority`, Ultrafast requests `service_tier: ultrafast`, and `reasoning.effort` is independent of both.

Only public model IDs from the core enter `cpa-gui-model-catalog.json`. The public list can specify speeds directly. Otherwise EasyCLIProxyAPI uses the Codex client catalog, which can contain shared templates rather than account-specific availability.

When preparing a configuration or template, saving catalog edits, or refreshing the managed catalog, EasyCLIProxyAPI checks eligible OpenAI routes against the active Codex OAuth accounts registered for each route. The core requests the OpenAI Codex model list using its own credentials and proxy settings. No model inference is requested. Only speed metadata is imported from this response, not prompts, account identifiers, or tokens. Simply browsing models does not trigger these calls.

Shared routes use the intersection of advertised tiers. Separate account prefixes can expose different speeds for the same model. Discovery is limited to eight active Codex OAuth accounts, three concurrent lookups, and eight seconds total. Larger pools and unsuccessful lookups fall back to core metadata. If speed metadata is absent, existing template defaults apply. Displaying a speed does not grant access or change routing, and the upstream service decides whether to honor it.
