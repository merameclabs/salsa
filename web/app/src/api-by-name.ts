// The methods of @salsa/api's `Api` that the app tells by their names as it runs: step-up.ts asks
// a person's passkey for what a refused call was for, which the call's name says. The app's build
// names every other method by a letter or two (web/scripts/api-methods.ts): a method's name is
// read here first, so a name the build made short is never read for what it says.

/** Whether the app reads the name of the API's `method`: a launch (a watch of someone's session
 * is one), and the calls that read a recording. */
export function toldByName(method: string): boolean {
  return method === 'launchCreate' || method.startsWith('recording');
}
