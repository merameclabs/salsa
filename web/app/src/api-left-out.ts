// The methods of @salsa/api's `Api` the app never calls, which its build leaves out
// (web/scripts/api-methods.ts): an agent's own calls
// (sessions, jobs, files, `act`, signed with DPoP, which the app's cookie can't do), a target's
// registration, an embed ticket and an embedding page's own calls (its events, and the grants of a
// terminal's files and a recording), a session's files (`FileMoves` of @salsa/client asks for its
// own), the OpenAPI document, the two pictures an `<img>` loads by
// its address (`approvalScreen`, `recordingImage`), and a few calls no view makes. The app's `api`
// (api.ts) is typed without them, so tsc says when the app calls one: take it off this list then.

export const API_LEFT_OUT = [
  // A launch is redeemed in its own request (tickets.ts): the app redeems no code.
  'ticketRedeem',
  'sessionOpen',
  'sessionList',
  'sessionClose',
  'sessionFiles',
  'sessionFilesDismiss',
  'sessionFileDownload',
  'sessionFileUpload',
  'sessionFolder',
  'sessionFolderCreate',
  'sessionTransfers',
  'sessionTransfer',
  'sessionTransferCancel',
  'sessionTransferCreate',
  'sessionTransferData',
  'sessionTransferPart',
  'sessionLinkCreate',
  'sessionLinkClose',
  'shellRun',
  'shellWrite',
  'fsRead',
  'fsWrite',
  'getOpenapi',
  'act',
  'observe',
  'annotate',
  'targetRegister',
  'targetRemove',
  'embedTicket',
  'embedEvents',
  'embedFiles',
  'embedPlayback',
  'adminSecretDelete',
  'adminPrincipalGet',
  'approvalScreen',
  'skillGet',
  'approvalList',
  'adminTargetGroupGet',
  'adminClientWaitingList',
  'waitEvent',
  'requestHuman',
  'recordingImage',
] as const;

export type ApiLeftOut = (typeof API_LEFT_OUT)[number];
