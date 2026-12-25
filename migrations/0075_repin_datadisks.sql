-- The content hash of a datadisk no longer covers its 3D models (.glb), so hashes pinned by an
-- older server no longer match. Forget them once; the next load of each world pins them again.
UPDATE world_datadisks SET sha256 = NULL;
