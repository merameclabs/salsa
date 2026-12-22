// Salsa's built-in policy. `salsa policy set FILE` replaces it, and `salsa policy schema`
// prints what a decision knows.

// Agents may do what their rights allow...
@id("allow")
permit (principal, action, resource);

// ...but running commands, sudo, writing files and using a desktop's pointer or keyboard on a target
// tagged prod need the confirmation of the user the agent acts for. Seeing a desktop doesn't.
@id("confirm-prod")
@hold("confirm")
permit (
  principal,
  action in [Salsa::Action::"shell.run", Salsa::Action::"secret.sudo", Salsa::Action::"file.write", Salsa::Action::"pointer", Salsa::Action::"keyboard"],
  resource
)
when { resource.tags.contains("prod") };

// So does typing into a job there. A signal, which can only stop a job, doesn't.
@id("confirm-prod-input")
@hold("confirm")
permit (principal, action == Salsa::Action::"shell.write", resource)
when { resource.tags.contains("prod") && context.signal == "" };

// A message to a person (a run's message_person) is sent once the user the agent acts for
// confirms it, on any target.
@id("confirm-message")
@hold("confirm")
permit (principal, action == Salsa::Action::"person.message", resource);

// Typing a vault secret into a desktop (an act's type_secret: secret.type) needs the confirmation of
// the user the agent acts for, on any target: they see the field it types into, and it types only
// if that part of the screen is still as they saw it. A secret.type that no permit holds is typed
// only into a field template of the target that matched (context.template, "" for none): a field
// a person confirmed once and an admin registered. To let one go without a person, give this
// permit `unless { context.template == "NAME" }`.
@id("confirm-secret-type")
@hold("confirm")
permit (principal, action == Salsa::Action::"secret.type", resource);

// A desktop act (pointer, keyboard) also names the window it is in: context.window, the title of
// the window at its first point when it starts with the pointer (the one a click clicks in), else
// of the window with the focus, where the server can read it (a desktop whose X display
// [x_displays] names: on its own machine, or on the machine an SSH target reaches), else "". A
// policy can hold one page of one application, by key or by click, rather than every act on a
// desktop tagged prod:
//
//   @id("confirm-submit")
//   @hold("confirm")
//   permit (principal, action in [Salsa::Action::"pointer", Salsa::Action::"keyboard"], resource)
//   when { context.window like "Submit CHG* for approval*" };
