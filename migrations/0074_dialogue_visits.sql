-- Nodes of dialogues a player has already seen. An answer that leads to a seen node is shown greyed out in the client, and a
-- datadisk can offer a choice only after a node was reached (`visited` condition). Stored per character, like story flags.
CREATE TABLE player_dialogue_visits (
    player_id BIGINT NOT NULL REFERENCES players(id) ON DELETE CASCADE,
    dialogue_id TEXT NOT NULL CHECK (char_length(dialogue_id) BETWEEN 3 AND 160),
    node_id TEXT NOT NULL CHECK (char_length(node_id) BETWEEN 1 AND 64),
    PRIMARY KEY (player_id, dialogue_id, node_id)
);
