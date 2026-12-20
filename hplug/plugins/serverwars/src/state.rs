//! Serverwars lobby / queue / match state, as `LobbyService`, `QueueService` and `MatchService` keep it (one global
//! lobby of 1..=10 players). Pure: no server, no network. Error keys are the language-file keys the Java code throws.

pub const MAX_LOBBY_SIZE: usize = 10;
pub const MIN_LOBBY_SIZE: usize = 1;
/// `QueueService.QUEUE_COOLDOWN_AFTER_ENTER` / `_AFTER_LEAVE`, in ticks.
pub const COOLDOWN_AFTER_ENTER: u64 = 30;
pub const COOLDOWN_AFTER_LEAVE: u64 = 80;

#[derive(Clone, Debug, PartialEq)]
pub struct Participant {
    pub uuid: u128,
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Open,
    InviteOnly,
}

impl Access {
    pub const ALL: [Access; 2] = [Access::Open, Access::InviteOnly];
    pub fn value(self) -> &'static str {
        match self {
            Access::Open => "open",
            Access::InviteOnly => "invite-only",
        }
    }
    pub fn from_value(v: &str) -> Option<Access> {
        Access::ALL.into_iter().find(|a| a.value() == v)
    }
    pub fn title(self) -> &'static str {
        match self {
            Access::Open => "Open",
            Access::InviteOnly => "Invite only",
        }
    }
    pub fn description(self) -> &'static str {
        match self {
            Access::Open => "Any player on this server can join the Serverwars lobby.",
            Access::InviteOnly => "Only invited players can join the Serverwars lobby.",
        }
    }
    pub fn material(self) -> &'static str {
        match self {
            Access::Open => "minecraft:oak_door",
            Access::InviteOnly => "minecraft:iron_door",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct GameType {
    pub name: String,
    /// Bukkit `Material` name from the API (`LEATHER_BOOTS`).
    pub material: String,
    pub description: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Lobby {
    pub participants: Vec<Participant>,
    /// Invited player uuids.
    pub invitations: Vec<u128>,
    pub access: Access,
    pub game: GameType,
}

/// A failure the Java code reports with a language key (and the arguments its `{n}` takes).
#[derive(Clone, Debug, PartialEq)]
pub struct Fail {
    pub key: &'static str,
    pub args: Vec<String>,
}

fn fail(key: &'static str) -> Fail {
    Fail { key, args: vec![] }
}
fn fail_with(key: &'static str, args: Vec<String>) -> Fail {
    Fail { key, args }
}

#[derive(Clone, Debug, Default)]
pub struct ServerInfo {
    pub uuid: String,
    pub slug: String,
}

#[derive(Default)]
pub struct Core {
    pub lobby: Option<Lobby>,
    /// `MatchService.matchUuid`.
    pub match_uuid: Option<String>,
    /// `QueueService.queueUuid`.
    pub queue_uuid: Option<String>,
    pub queue_enter_ms: Option<u64>,
    /// `QueueService.cooldownTaskId`: while now < this tick the queue buttons do nothing.
    pub cooldown_until: u64,
    pub game_types: Vec<GameType>,
    pub server: Option<ServerInfo>,
}

impl Core {
    pub fn has_match(&self) -> bool {
        self.match_uuid.is_some()
    }
    pub fn in_queue(&self) -> bool {
        self.queue_uuid.is_some()
    }
    pub fn cooling(&self, tick: u64) -> bool {
        tick < self.cooldown_until
    }
    pub fn game_type(&self, name: &str) -> Option<&GameType> {
        self.game_types.iter().find(|g| g.name == name)
    }

    fn lobby_mut(&mut self, no_lobby: &'static str) -> Result<&mut Lobby, Fail> {
        self.lobby.as_mut().ok_or_else(|| fail(no_lobby))
    }
    fn busy(&self) -> Result<(), Fail> {
        if self.has_match() {
            Err(fail("command.error.preparing_match"))
        } else {
            Ok(())
        }
    }

    /// `LobbyService.createLobby`.
    pub fn create_lobby(&mut self, access: Access, game: GameType) -> Result<Lobby, Fail> {
        if self.lobby.is_some() {
            return Err(fail("command.lobby.create.error.too_many_existing_lobbies"));
        }
        let l = Lobby {
            participants: vec![],
            invitations: vec![],
            access,
            game,
        };
        self.lobby = Some(l.clone());
        Ok(l)
    }

    /// `updateLobbyAccessType`: a change drops every invitation.
    pub fn set_access(&mut self, access: Access) -> Result<Lobby, Fail> {
        let busy = self.has_match();
        let l = self.lobby_mut("command.lobby.set.error.no_lobby")?;
        if busy {
            return Err(fail("command.error.preparing_match"));
        }
        if l.access == access {
            return Err(fail("command.lobby.set.error.nothing_changed"));
        }
        l.access = access;
        l.invitations.clear();
        Ok(l.clone())
    }

    pub fn set_game(&mut self, game: GameType) -> Result<Lobby, Fail> {
        let busy = self.has_match();
        let l = self.lobby_mut("command.lobby.set.error.no_lobby")?;
        if busy {
            return Err(fail("command.error.preparing_match"));
        }
        if l.game == game {
            return Err(fail("command.lobby.set.error.nothing_changed"));
        }
        l.game = game;
        Ok(l.clone())
    }

    /// `playerJoinLobby`: `force` skips the invite-only rule (the creator, `/serverwars lobby join <player>` is
    /// not forced: the Java command passes the plain join).
    pub fn join(&mut self, uuid: u128, name: &str, force: bool) -> Result<Lobby, Fail> {
        let busy = self.has_match();
        let l = self.lobby_mut("command.lobby.join.error.no_lobby")?;
        if busy {
            return Err(fail("command.error.preparing_match"));
        }
        if l.participants.iter().any(|p| p.uuid == uuid) {
            return Err(fail("command.lobby.join.error.already_in_lobby"));
        }
        if l.participants.len() >= MAX_LOBBY_SIZE {
            return Err(fail("command.lobby.join.error.lobby_full"));
        }
        if !force && l.access == Access::InviteOnly {
            return self.accept(uuid, name);
        }
        let l = self.lobby.as_mut().unwrap();
        l.participants.push(Participant {
            uuid,
            name: name.to_owned(),
        });
        Ok(l.clone())
    }

    pub fn leave(&mut self, uuid: u128) -> Result<Lobby, Fail> {
        let busy = self.has_match();
        let l = self.lobby_mut("command.lobby.leave.error.no_lobby")?;
        if !l.participants.iter().any(|p| p.uuid == uuid) {
            return Err(fail("command.lobby.leave.error.not_in_lobby"));
        }
        if busy {
            return Err(fail("command.error.preparing_match"));
        }
        l.participants.retain(|p| p.uuid != uuid);
        Ok(l.clone())
    }

    pub fn kick(&mut self, uuid: u128) -> Result<Lobby, Fail> {
        let busy = self.has_match();
        let l = self.lobby_mut("command.lobby.kick.error.no_lobby")?;
        if !l.participants.iter().any(|p| p.uuid == uuid) {
            return Err(fail("command.lobby.kick.error.not_in_lobby"));
        }
        if busy {
            return Err(fail("command.error.preparing_match"));
        }
        l.participants.retain(|p| p.uuid != uuid);
        Ok(l.clone())
    }

    /// `createLobbyInvitation`. The Java self-invite test compares a `Participant` with a UUID and never fires, so
    /// inviting yourself ends at "already in the lobby" (the inviter is a participant); kept as is.
    pub fn invite(
        &mut self,
        inviter: u128,
        invitee: u128,
        invitee_name: &str,
    ) -> Result<Lobby, Fail> {
        let busy = self.has_match();
        let l = self.lobby_mut("command.lobby.invite.error.no_lobby")?;
        if !l.participants.iter().any(|p| p.uuid == inviter) {
            return Err(fail("command.lobby.invite.error.inviter_not_in_lobby"));
        }
        if busy {
            return Err(fail("command.error.preparing_match"));
        }
        if l.participants.iter().any(|p| p.uuid == invitee) {
            return Err(fail_with(
                "command.lobby.invite.error.invitee_already_in_lobby",
                vec![invitee_name.to_owned()],
            ));
        }
        if l.invitations.contains(&invitee) {
            return Err(fail_with(
                "command.lobby.invite.error.invitee_already_invited",
                vec![invitee_name.to_owned()],
            ));
        }
        if l.participants.len() >= MAX_LOBBY_SIZE {
            return Err(fail("command.lobby.invite.error.lobby_full"));
        }
        l.invitations.push(invitee);
        Ok(l.clone())
    }

    pub fn uninvite(&mut self, invitee: u128, invitee_name: &str) -> Result<Lobby, Fail> {
        let l = self.lobby_mut("command.lobby.uninvite.error.no_lobby")?;
        if l.participants.iter().any(|p| p.uuid == invitee) {
            return Err(fail_with(
                "command.lobby.uninvite.error.uninvitee_already_in_lobby",
                vec![invitee_name.to_owned()],
            ));
        }
        if !l.invitations.contains(&invitee) {
            return Err(fail("command.lobby.uninvite.error.uninvitee_not_invited"));
        }
        l.invitations.retain(|u| *u != invitee);
        Ok(l.clone())
    }

    pub fn accept(&mut self, invitee: u128, name: &str) -> Result<Lobby, Fail> {
        let busy = self.has_match();
        let l = self.lobby_mut("command.lobby.invite.accept.error.no_lobby")?;
        if busy {
            return Err(fail("command.error.preparing_match"));
        }
        if l.participants.len() >= MAX_LOBBY_SIZE {
            return Err(fail("command.lobby.invite.accept.error.lobby_full"));
        }
        if l.participants.iter().any(|p| p.uuid == invitee) {
            return Err(fail("command.lobby.invite.accept.error.already_joined"));
        }
        if !l.invitations.contains(&invitee) {
            return Err(fail("command.lobby.invite.accept.error.not_invited"));
        }
        l.invitations.retain(|u| *u != invitee);
        l.participants.push(Participant {
            uuid: invitee,
            name: name.to_owned(),
        });
        Ok(l.clone())
    }

    pub fn decline(&mut self, invitee: u128) -> Result<Lobby, Fail> {
        let l = self.lobby_mut("command.lobby.invite.decline.error.no_lobby")?;
        if !l.invitations.contains(&invitee) {
            return Err(fail("command.lobby.invite.decline.error.not_invited"));
        }
        if l.participants.iter().any(|p| p.uuid == invitee) {
            return Err(fail("command.lobby.invite.decline.error.already_joined"));
        }
        l.invitations.retain(|u| *u != invitee);
        Ok(l.clone())
    }

    /// `deleteLobby`: refused while a match is being prepared.
    pub fn delete(&mut self) -> Result<Lobby, Fail> {
        self.busy()
            .map_err(|_| fail("command.error.preparing_match"))?;
        self.lobby
            .take()
            .ok_or_else(|| fail("command.lobby.delete.error.no_lobby"))
    }

    /// `QueueService.enterQueue` checks that come before the API call. `Ok(())` means: go to the server.
    pub fn can_enter_queue(&self, tick: u64) -> Result<(), Option<Fail>> {
        if self.cooling(tick) {
            return Err(None); // silently ignored
        }
        if self.queue_uuid.is_some() {
            return Err(Some(fail("command.queue.enter.error.already_in_queue")));
        }
        let Some(l) = &self.lobby else {
            return Err(Some(fail("command.queue.enter.error.no_lobby")));
        };
        if l.participants.len() < MIN_LOBBY_SIZE {
            return Err(Some(fail_with(
                "command.queue.enter.error.not_enough_players",
                vec![l.participants.len().to_string(), MIN_LOBBY_SIZE.to_string()],
            )));
        }
        Ok(())
    }
}

/// `lobby.status.action_bar` argument 0: the game name with its first letter upper-cased.
pub fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// `QueueTimerService.formatTime`.
pub fn format_time(seconds: u64) -> String {
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}

/// The message key's prefix class: `Translations.get` prefixes keys containing "error" or "success".
pub fn prefix_for(key: &str) -> Option<&'static str> {
    if key.contains("error") {
        Some("prefix.error_message")
    } else if key.contains("success") {
        Some("prefix.success_message")
    } else {
        None
    }
}

/// `PlayerKt.sendPlayerToMatch` / `Lobby.sendParticipantsToMatch`: the console `transfer` line, with the slug, host
/// and name cleaned as the Java code does, except that a name keeps '.': Floodgate's Bedrock prefix (without it
/// `.Steve` would move the Java player `Steve`). None when a part is empty after cleaning.
pub fn transfer_line(slug: &str, host: &str, name: &str) -> Option<String> {
    let slug: String = slug
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    let host: String = host
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '.' || *c == '-')
        .collect();
    let name: String = name
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '_' || *c == '.')
        .collect();
    if slug.trim().is_empty() || host.trim().is_empty() || name.trim().is_empty() {
        return None;
    }
    Some(format!("transfer {slug}.{host} 25565 {name}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(n: &str) -> GameType {
        GameType {
            name: n.into(),
            material: "STONE".into(),
            description: vec![],
        }
    }
    fn core() -> Core {
        let mut c = Core::default();
        c.game_types = vec![game("pvp"), game("race")];
        c
    }

    #[test]
    fn create_join_leave_and_limits() {
        let mut c = core();
        assert_eq!(
            c.join(1, "A", false).unwrap_err().key,
            "command.lobby.join.error.no_lobby"
        );
        c.create_lobby(Access::Open, game("pvp")).unwrap();
        assert_eq!(
            c.create_lobby(Access::Open, game("pvp")).unwrap_err().key,
            "command.lobby.create.error.too_many_existing_lobbies"
        );
        c.join(1, "A", true).unwrap();
        assert_eq!(
            c.join(1, "A", false).unwrap_err().key,
            "command.lobby.join.error.already_in_lobby"
        );
        for i in 2..=10u128 {
            c.join(i, "x", false).unwrap();
        }
        assert_eq!(c.lobby.as_ref().unwrap().participants.len(), 10);
        assert_eq!(
            c.join(11, "B", false).unwrap_err().key,
            "command.lobby.join.error.lobby_full"
        );
        c.leave(2).unwrap();
        assert_eq!(
            c.leave(2).unwrap_err().key,
            "command.lobby.leave.error.not_in_lobby"
        );
        assert_eq!(c.lobby.as_ref().unwrap().participants.len(), 9);
    }

    #[test]
    fn invite_only_join_needs_an_invitation_and_access_change_clears_them() {
        let mut c = core();
        c.create_lobby(Access::InviteOnly, game("pvp")).unwrap();
        c.join(1, "Owner", true).unwrap();
        // joining an invite-only lobby without an invite goes through accept(): "not invited"
        assert_eq!(
            c.join(2, "B", false).unwrap_err().key,
            "command.lobby.invite.accept.error.not_invited"
        );
        c.invite(1, 2, "B").unwrap();
        assert_eq!(
            c.invite(1, 2, "B").unwrap_err().key,
            "command.lobby.invite.error.invitee_already_invited"
        );
        // the invitee joins with a plain join: the invitation is consumed
        c.join(2, "B", false).unwrap();
        assert!(c.lobby.as_ref().unwrap().invitations.is_empty());
        c.invite(1, 3, "C").unwrap();
        c.set_access(Access::Open).unwrap();
        assert!(c.lobby.as_ref().unwrap().invitations.is_empty());
        assert_eq!(
            c.set_access(Access::Open).unwrap_err().key,
            "command.lobby.set.error.nothing_changed"
        );
        assert_eq!(
            c.uninvite(3, "C").unwrap_err().key,
            "command.lobby.uninvite.error.uninvitee_not_invited"
        );
    }

    #[test]
    fn invite_rules_and_self_invite_quirk() {
        let mut c = core();
        c.create_lobby(Access::Open, game("pvp")).unwrap();
        assert_eq!(
            c.invite(1, 2, "B").unwrap_err().key,
            "command.lobby.invite.error.inviter_not_in_lobby"
        );
        c.join(1, "A", true).unwrap();
        // inviting yourself ends at "already in the lobby" (the Java self check never matches)
        let e = c.invite(1, 1, "A").unwrap_err();
        assert_eq!(
            (e.key, e.args),
            (
                "command.lobby.invite.error.invitee_already_in_lobby",
                vec!["A".to_string()]
            )
        );
        c.invite(1, 2, "B").unwrap();
        assert_eq!(
            c.decline(3).unwrap_err().key,
            "command.lobby.invite.decline.error.not_invited"
        );
        c.decline(2).unwrap();
        assert_eq!(
            c.accept(2, "B").unwrap_err().key,
            "command.lobby.invite.accept.error.not_invited"
        );
    }

    #[test]
    fn match_in_progress_blocks_everything() {
        let mut c = core();
        c.create_lobby(Access::Open, game("pvp")).unwrap();
        c.join(1, "A", true).unwrap();
        c.match_uuid = Some("m".into());
        for r in [
            c.set_game(game("race")),
            c.set_access(Access::InviteOnly),
            c.join(2, "B", false),
            c.leave(1),
            c.kick(1),
            c.invite(1, 2, "B"),
            c.delete(),
        ] {
            assert_eq!(r.unwrap_err().key, "command.error.preparing_match");
        }
        c.match_uuid = None;
        c.kick(1).unwrap();
        assert_eq!(
            c.kick(1).unwrap_err().key,
            "command.lobby.kick.error.not_in_lobby"
        );
        c.delete().unwrap();
        assert_eq!(
            c.delete().unwrap_err().key,
            "command.lobby.delete.error.no_lobby"
        );
    }

    #[test]
    fn queue_preconditions() {
        let mut c = core();
        assert_eq!(
            c.can_enter_queue(0).unwrap_err().unwrap().key,
            "command.queue.enter.error.no_lobby"
        );
        c.create_lobby(Access::Open, game("pvp")).unwrap();
        let e = c.can_enter_queue(0).unwrap_err().unwrap();
        assert_eq!(
            (e.key, e.args),
            (
                "command.queue.enter.error.not_enough_players",
                vec!["0".to_string(), "1".to_string()]
            )
        );
        c.join(1, "A", true).unwrap();
        assert!(c.can_enter_queue(0).is_ok());
        c.cooldown_until = 30;
        assert_eq!(c.can_enter_queue(10), Err(None));
        assert!(c.can_enter_queue(30).is_ok());
        c.queue_uuid = Some("q".into());
        assert_eq!(
            c.can_enter_queue(30).unwrap_err().unwrap().key,
            "command.queue.enter.error.already_in_queue"
        );
    }

    #[test]
    fn transfer_line_is_sanitised() {
        assert_eq!(
            transfer_line("my-slug_1", "serverwars.net", "Not_A_Hacker"),
            Some("transfer my-slug_1.serverwars.net 25565 Not_A_Hacker".into())
        );
        assert_eq!(
            transfer_line("a b;c", "x.y", "n; op"),
            Some("transfer abc.x.y 25565 nop".into())
        );
        assert_eq!(transfer_line(";;", "x.y", "n"), None);
        assert_eq!(
            transfer_line("s", "x.y", ".Bedrock_Kid"),
            Some("transfer s.x.y 25565 .Bedrock_Kid".into())
        );
        assert_eq!(format_time(75), "01:15");
        assert_eq!(capitalize("pvp"), "Pvp");
        assert_eq!(
            prefix_for("command.lobby.join.success"),
            Some("prefix.success_message")
        );
        assert_eq!(prefix_for("queue.time_in_queue.action_bar"), None);
    }
}
