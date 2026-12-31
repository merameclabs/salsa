// The hero clip's policy (tools/clips/scenes/hero.mjs): an agent may do what its rights allow,
// and whatever it does on the shop's refund page, a click or a key, waits for its person.
@id("allow")
permit (principal, action, resource);

@id("confirm-refund")
@hold("confirm")
permit (principal, action in [Salsa::Action::"pointer", Salsa::Action::"keyboard"], resource)
when { context.window like "Refund order*" };
