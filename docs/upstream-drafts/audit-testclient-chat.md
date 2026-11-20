# Draft: expose disguised chat to hp-client assertions

The protocol client already records SystemChat and PlayerChat. Add DisguisedChat decoding using
the existing plain component decoder, so real /say announcements can satisfy script assertions.
The first CoreProtect protocol run logged every CP_* announcement on the server but the client
ignored their packet type. No engine or server behavior changes. CoreProtect world-state marker
assertions exercise this path; the lane document records final protocol evidence.
