CREATE TABLE root_observation (root TEXT NOT NULL PRIMARY KEY, observation_id INTEGER NOT NULL);
INSERT INTO root_observation(root, observation_id) VALUES ('docs', 100);
PRAGMA user_version = 17;
