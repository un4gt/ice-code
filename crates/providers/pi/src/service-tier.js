// Loaded only in the RPC process owned by one Ice session.
export default function serviceTier(pi) {
  let selection;
  pi.registerCommand("ice-service-tier", {
    description: "Set the service tier for Ice Code requests",
    handler: async (args, ctx) => {
      const tier = args.trim();
      const model = ctx.model;
      selection = tier && model ? { tier, provider: model.provider, id: model.id } : undefined;
    },
  });

  pi.on("before_provider_request", (event, ctx) => {
    const model = ctx.model;
    if (!selection || model?.provider !== selection.provider || model.id !== selection.id) return;
    if (!Array.isArray(model.serviceTiers) || !model.serviceTiers.some(tier => tier?.id === selection.tier)) return;
    if (model.api === "anthropic-messages") {
      if (selection.tier === "fast") return { ...event.payload, speed: "fast" };
      return;
    }
    return { ...event.payload, service_tier: selection.tier };
  });
}
