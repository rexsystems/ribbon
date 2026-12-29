export interface Prop {
  key: string;
  group: string;
  label?: string;
  help?: string;
  type?: 'bool' | 'number' | 'text';
  options?: [string, string][];
  min?: number;
  max?: number;
  secret?: boolean;
}

export const GROUPS: [string, string][] = [
  ['general', 'General'],
  ['play', 'Gameplay'],
  ['world', 'World'],
  ['access', 'Who can join'],
  ['speed', 'Performance'],
  ['pack', 'Resource pack'],
  ['net', 'Network and remote access'],
  ['other', 'Other'],
];

/** Properties the form knows, in the order it shows them. Anything else in the file goes under Other. */
export const PROPS: Prop[] = [
  { key: 'motd', group: 'general', label: 'Message of the day', help: 'Shown in the server list, up to two lines. Colors start with §, like §a for green or §l for bold.' },
  { key: 'max-players', group: 'general', label: 'Player slots', type: 'number', min: 0, max: 100000 },
  { key: 'player-idle-timeout', group: 'general', label: 'Kick idle players after', type: 'number', min: 0, help: 'Minutes without moving. 0 never kicks.' },
  { key: 'enable-status', group: 'general', label: 'Show in the server list', type: 'bool', help: 'When off, the server looks offline but players can still join.' },
  { key: 'hide-online-players', group: 'general', label: 'Hide player names in the server list', type: 'bool' },

  { key: 'gamemode', group: 'play', label: 'Game mode', options: [['survival', 'Survival'], ['creative', 'Creative'], ['adventure', 'Adventure'], ['spectator', 'Spectator']], help: 'For new players.' },
  { key: 'difficulty', group: 'play', label: 'Difficulty', options: [['peaceful', 'Peaceful'], ['easy', 'Easy'], ['normal', 'Normal'], ['hard', 'Hard']] },
  { key: 'spawn-protection', group: 'play', label: 'Spawn protection', type: 'number', min: 0, help: 'Blocks around spawn only operators can change. 0 turns it off.' },
  { key: 'op-permission-level', group: 'play', label: 'Operator level', options: [['1', '1, bypass spawn protection'], ['2', '2, cheats and command blocks'], ['3', '3, kick, ban and op'], ['4', '4, everything']], help: 'What a new operator may do.' },
  { key: 'function-permission-level', group: 'play', label: 'Function level', options: [['1', '1'], ['2', '2'], ['3', '3'], ['4', '4']], help: 'What datapack functions may do.' },
  { key: 'pvp', group: 'play', label: 'Players can hurt each other', type: 'bool' },
  { key: 'force-gamemode', group: 'play', label: 'Reset the game mode on join', type: 'bool' },
  { key: 'hardcore', group: 'play', label: 'Hardcore', type: 'bool', help: 'Players who die can only watch.' },
  { key: 'allow-flight', group: 'play', label: 'Allow flying', type: 'bool', help: 'Turn on for mods or plugins that let players fly, or they get kicked.' },
  { key: 'enable-command-block', group: 'play', label: 'Command blocks', type: 'bool' },
  { key: 'allow-nether', group: 'play', label: 'Nether', type: 'bool' },
  { key: 'spawn-monsters', group: 'play', label: 'Monsters', type: 'bool' },
  { key: 'spawn-animals', group: 'play', label: 'Animals', type: 'bool' },
  { key: 'spawn-npcs', group: 'play', label: 'Villagers', type: 'bool' },

  { key: 'level-name', group: 'world', label: 'World folder', help: 'A new name makes a new world. The old folder stays.' },
  { key: 'level-seed', group: 'world', label: 'Seed', help: 'Only used when a world is made.' },
  { key: 'level-type', group: 'world', label: 'World type', options: [['minecraft:normal', 'Normal'], ['minecraft:flat', 'Flat'], ['minecraft:large_biomes', 'Large biomes'], ['minecraft:amplified', 'Amplified'], ['minecraft:single_biome_surface', 'Single biome']], help: 'Only used when a world is made.' },
  { key: 'generator-settings', group: 'world', label: 'Generator settings', help: 'JSON for flat worlds.' },
  { key: 'max-world-size', group: 'world', label: 'World border', type: 'number', min: 1, max: 29999984, help: 'Blocks from the center.' },
  { key: 'initial-enabled-packs', group: 'world', label: 'Datapacks for new worlds' },
  { key: 'initial-disabled-packs', group: 'world', label: 'Datapacks left out of new worlds' },
  { key: 'generate-structures', group: 'world', label: 'Villages and other structures', type: 'bool' },

  { key: 'online-mode', group: 'access', label: 'Check Minecraft accounts', type: 'bool', help: 'When off, anyone can join under any name. Only turn it off behind a proxy.' },
  { key: 'white-list', group: 'access', label: 'Whitelist', type: 'bool', help: 'Only players on the list can join.' },
  { key: 'enforce-whitelist', group: 'access', label: 'Kick players removed from the whitelist', type: 'bool' },
  { key: 'enforce-secure-profile', group: 'access', label: 'Require signed chat', type: 'bool', help: 'Only players with a Mojang signed key can join.' },
  { key: 'prevent-proxy-connections', group: 'access', label: 'Block VPNs and proxies', type: 'bool' },
  { key: 'accepts-transfers', group: 'access', label: 'Accept players sent by other servers', type: 'bool' },

  { key: 'view-distance', group: 'speed', label: 'View distance', type: 'number', min: 2, max: 32, help: 'Chunks sent to players, 2 to 32. Lower is lighter.' },
  { key: 'simulation-distance', group: 'speed', label: 'Simulation distance', type: 'number', min: 2, max: 32, help: 'Chunks around players where mobs and crops are active.' },
  { key: 'entity-broadcast-range-percentage', group: 'speed', label: 'Entity range', type: 'number', min: 10, max: 1000, help: 'Percent. How far away players see mobs and items.' },
  { key: 'max-tick-time', group: 'speed', label: 'Watchdog', type: 'number', min: -1, help: 'Milliseconds a tick may take before the server stops itself. -1 turns it off.' },
  { key: 'network-compression-threshold', group: 'speed', label: 'Compress packets over', type: 'number', min: -1, help: 'Bytes. -1 turns compression off.' },
  { key: 'max-chained-neighbor-updates', group: 'speed', label: 'Chained block updates', type: 'number' },
  { key: 'pause-when-empty-seconds', group: 'speed', label: 'Pause when empty after', type: 'number', help: 'Seconds without players. 0 or less never pauses.' },
  { key: 'region-file-compression', group: 'speed', label: 'World file compression', options: [['deflate', 'Deflate, smaller'], ['lz4', 'LZ4, faster'], ['none', 'None']] },
  { key: 'sync-chunk-writes', group: 'speed', label: 'Safe world saving', type: 'bool', help: 'Slower, but protects the world if the machine crashes.' },
  { key: 'use-native-transport', group: 'speed', label: 'Faster networking on Linux', type: 'bool' },

  { key: 'resource-pack', group: 'pack', label: 'Download link' },
  { key: 'resource-pack-sha1', group: 'pack', label: 'SHA-1 of the file', help: 'Lets players keep the pack instead of loading it every time.' },
  { key: 'resource-pack-prompt', group: 'pack', label: 'Message shown to players' },
  { key: 'resource-pack-id', group: 'pack', label: 'Pack UUID' },
  { key: 'require-resource-pack', group: 'pack', label: 'Players have to use it', type: 'bool' },

  { key: 'server-port', group: 'net', label: 'Port', type: 'number' },
  { key: 'server-ip', group: 'net', label: 'Address' },
  { key: 'rate-limit', group: 'net', label: 'Packets per second', type: 'number', min: 0, help: 'Players over it are kicked. 0 has no limit.' },
  { key: 'query.port', group: 'net', label: 'Query port', type: 'number' },
  { key: 'rcon.port', group: 'net', label: 'RCON port', type: 'number' },
  { key: 'rcon.password', group: 'net', label: 'RCON password', secret: true },
  { key: 'enable-query', group: 'net', label: 'Query', type: 'bool', help: 'Lets server lists ask for details.' },
  { key: 'enable-rcon', group: 'net', label: 'RCON', type: 'bool', help: 'Remote console. Set a strong password first.' },
  { key: 'broadcast-rcon-to-ops', group: 'net', label: 'Show RCON commands to operators', type: 'bool' },
  { key: 'broadcast-console-to-ops', group: 'net', label: 'Show console commands to operators', type: 'bool' },
  { key: 'log-ips', group: 'net', label: 'Write player addresses to the log', type: 'bool' },

  { key: 'management-server-secret', group: 'other', secret: true },
  { key: 'management-server-tls-keystore-password', group: 'other', secret: true },
];
