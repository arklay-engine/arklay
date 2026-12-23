-- Zombie 0x12: `Em10_Init` draws twice more for it.

local zombie = require("/lib/zombie")

local VARIANT <const> = { looks = true }

function update(e)
    zombie.run(e, VARIANT)
end
