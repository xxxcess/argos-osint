
-- Only verified Nexus previews are projected. Nodes and directed edges belong
-- to a single published job and retain its authorized source revision.
DEFINE TABLE IF NOT EXISTS analysis_graph_node SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS job ON analysis_graph_node TYPE record<job>;
DEFINE FIELD IF NOT EXISTS owner ON analysis_graph_node TYPE string;
DEFINE FIELD IF NOT EXISTS revision ON analysis_graph_node TYPE string;
DEFINE FIELD IF NOT EXISTS label ON analysis_graph_node TYPE string;
DEFINE INDEX IF NOT EXISTS analysis_graph_node_job ON analysis_graph_node FIELDS job;

DEFINE TABLE IF NOT EXISTS analysis_graph_edge TYPE RELATION
    IN analysis_graph_node OUT analysis_graph_node SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS job ON analysis_graph_edge TYPE record<job>;
DEFINE FIELD IF NOT EXISTS owner ON analysis_graph_edge TYPE string;
DEFINE FIELD IF NOT EXISTS revision ON analysis_graph_edge TYPE string;
DEFINE FIELD IF NOT EXISTS kind ON analysis_graph_edge TYPE string
    ASSERT $value IN ['recorded', 'shared_attribute', 'candidate'];
DEFINE INDEX IF NOT EXISTS analysis_graph_edge_job ON analysis_graph_edge FIELDS job;

DEFINE EVENT IF NOT EXISTS analysis_graph_retired ON job WHEN $event = 'DELETE' THEN {
    DELETE analysis_graph_edge WHERE job = $before.id RETURN NONE;
    DELETE analysis_graph_node WHERE job = $before.id RETURN NONE;
};
