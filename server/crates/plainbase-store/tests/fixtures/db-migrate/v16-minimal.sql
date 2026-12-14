CREATE TABLE id_map (
  root TEXT NOT NULL, path TEXT NOT NULL, id BLOB NOT NULL, materialized INTEGER NOT NULL,
  PRIMARY KEY (root, path), UNIQUE (id)
);
CREATE TABLE root_observation (root TEXT NOT NULL PRIMARY KEY, observation_id INTEGER NOT NULL);
