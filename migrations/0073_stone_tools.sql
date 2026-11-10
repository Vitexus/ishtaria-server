-- Stone tools: a rough hand axe and pick knapped from three stones, with no tool and no station.
-- They work like the iron ones but swing for half as much (etc/resources.json) and wear out
-- sooner, so a character whose starter axe and pickaxe have broken always has a way back into
-- the gathering loop. With bare hands a small rock can be worked slowly for its first stones.

INSERT INTO item_types (id, name, calories, capacity_bonus, stack_limit, multi_slot, slot_cost, category, max_durability) VALUES
    ('stone_axe', 'Stone axe', 0, 0, 5, false, 1, 'tool', 40),
    ('stone_pickaxe', 'Stone pickaxe', 0, 0, 5, false, 1, 'tool', 40);
