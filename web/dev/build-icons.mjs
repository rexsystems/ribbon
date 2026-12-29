// Writes src/icons/<pack>.json: other icon sets for the icons the panel uses,
// picked in Admin > Theme studio. The packs are not dependencies of the UI:
//
//   mkdir /tmp/icons && cd /tmp/icons
//   npm i --ignore-scripts @hugeicons/core-free-icons pixelarticons @phosphor-icons/core
//   node <repo>/web/dev/build-icons.mjs /tmp/icons
//
// An icon missing here keeps its Lucide drawing.
import fs from 'node:fs';
import path from 'node:path';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';

const from = path.resolve(process.argv[2] || '.', 'node_modules');
const out = fileURLToPath(new URL('../src/icons/', import.meta.url));

// Lucide export: [Hugeicons, Pixelarticons, Phosphor]
const MAP = {
  Activity: ['Activity01', 'chart-line|analytics|chart', 'pulse'],
  AlertTriangle: ['Alert02', 'warning-diamond', 'warning'],
  Archive: ['Archive02|Archive01|Archive', 'archive', 'archive'],
  ArrowDownToLine: ['Download04|Download01', 'arrow-bar-down', 'arrow-line-down'],
  ArrowDownUp: ['ArrowUpDown', 'sort-vertical', 'arrows-down-up'],
  ArrowUp: ['ArrowUp02|ArrowUp01', 'arrow-up', 'arrow-up'],
  Ban: ['UnavailableCircle|Cancel01|Block', 'cancel', 'prohibit'],
  Bell: ['Notification03|Notification01', 'bell', 'bell'],
  Blocks: ['PuzzleIcon|Puzzle', 'blocks', 'puzzle-piece'],
  Boxes: ['PackageIcon|Package|DeliveryBox01', 'grid-2x2', 'package'],
  CalendarClock: ['CalendarSetting01|Calendar03', 'calendar-text', 'calendar-check'],
  Check: ['Tick02', 'check', 'check'],
  CheckCircle2: ['CheckmarkCircle02', 'checkbox-on', 'check-circle'],
  ChevronLeft: ['ArrowLeft01', 'chevron-left', 'caret-left'],
  ChevronRight: ['ArrowRight01', 'chevron-right', 'caret-right'],
  ChevronsUpDown: ['UnfoldMore', 'chevrons-vertical', 'caret-up-down'],
  CircleAlert: ['AlertCircle', 'square-alert', 'warning-circle'],
  Clock: ['Clock01', 'clock', 'clock'],
  Code2: ['SourceCode|Code', 'code', 'code'],
  Command: ['Command', 'command', 'command'],
  Compass: ['Compass01|Compass', 'compass', 'compass'],
  Copy: ['Copy01', 'copy', 'copy'],
  CornerDownLeft: ['ArrowMoveDownLeft|ArrowTurnBackward', 'corner-down-left', 'arrow-elbow-down-left'],
  Cpu: ['Cpu|CpuIcon', 'cpu', 'cpu'],
  Crown: ['Crown', 'crown', 'crown-simple|crown'],
  Database: ['Database|Database01', 'database', 'database'],
  Download: ['Download04|Download01', 'download', 'download-simple'],
  Egg: ['EggsIcon|Eggs|Egg', 'egg|circle|shapes', 'egg'],
  EllipsisVertical: ['MoreVertical', 'more-vertical', 'dots-three-vertical'],
  ExternalLink: ['LinkSquare02|LinkSquare01', 'external-link', 'arrow-square-out'],
  Eye: ['View|Eye', 'eye', 'eye'],
  File: ['File01', 'file', 'file'],
  FileArchive: ['FileZip|Zip01', 'archive', 'file-zip'],
  FileCode: ['FileScript|SourceCodeSquare|CodeSquare', 'file-code|script-text|code', 'file-code'],
  FilePlus: ['FileAdd', 'file-plus|plus-box', 'file-plus'],
  FilePlus2: ['FileAdd', 'file-plus|plus-box', 'file-plus'],
  FileText: ['File02|File01', 'file-text', 'file-text'],
  Fingerprint: ['FingerPrint', 'fingerprint|key', 'fingerprint'],
  Folder: ['Folder01', 'folder', 'folder'],
  FolderOpen: ['Folder02|FolderOpen', 'folder', 'folder-open'],
  FolderPlus: ['FolderAdd', 'folder-plus', 'folder-plus'],
  FolderTree: ['FolderTree|FolderDetails', 'folder|section', 'tree-structure'],
  Globe: ['Globe02|Globe', 'globe', 'globe'],
  HardDrive: ['HardDrive', 'hard-drive|server', 'hard-drives'],
  History: ['TransactionHistory|WorkHistory|Clock04', 'clock', 'clock-counter-clockwise'],
  Image: ['Image01', 'image', 'image'],
  ImagePlus: ['ImageAdd01|ImageAdd02', 'image-new', 'image-square'],
  Inbox: ['Inbox|InboxIcon', 'inbox', 'tray'],
  Info: ['InformationCircle', 'info-box', 'info'],
  Key: ['Key01', 'key', 'key'],
  KeyRound: ['Key02|Key01', 'key', 'key'],
  Layers: ['Layers01', 'layers|copy', 'stack'],
  LayoutDashboard: ['DashboardSquare01', 'layout', 'squares-four'],
  LayoutGrid: ['GridView|DashboardSquare02', 'grid-2x2-2', 'squares-four'],
  Link2: ['Link01|Link04', 'link', 'link-simple'],
  Lock: ['SquareLock02|SquareLock01', 'lock', 'lock-simple'],
  LogIn: ['Login01|Login03', 'login', 'sign-in'],
  LogOut: ['Logout01|Logout03', 'logout', 'sign-out'],
  Map: ['MapsLocation01|Maps', 'map', 'map-trifold'],
  MapPin: ['Location01', 'map-pin', 'map-pin'],
  Maximize2: ['ArrowExpand01', 'expand', 'arrows-out-simple'],
  MemoryStick: ['RamMemory', 'memory-stick', 'memory'],
  Minimize2: ['ArrowShrink01|ArrowShrink02', 'collapse', 'arrows-in-simple'],
  Moon: ['Moon02', 'moon', 'moon'],
  MoreHorizontal: ['MoreHorizontal', 'more-horizontal', 'dots-three'],
  Network: ['HierarchySquare01|ConnectIcon|Connect', 'plug|sitemap', 'network'],
  Package: ['PackageIcon|Package', 'package', 'package'],
  PackageOpen: ['PackageOpen', 'package', 'package'],
  Palette: ['PaintBoard|ColorPicker', 'paint-bucket|colors-swatch|shapes', 'palette'],
  Pencil: ['PencilEdit02|Edit02', 'pencil', 'pencil-simple'],
  Play: ['Play|PlayIcon', 'play', 'play'],
  Plus: ['PlusSign|Add01', 'plus', 'plus'],
  Power: ['Power|PowerIcon|PowerSocket01', 'power', 'power'],
  RefreshCw: ['Refresh', 'refresh', 'arrows-clockwise'],
  Rocket: ['Rocket01', 'rocket|zap', 'rocket-launch'],
  RotateCcw: ['RotateLeft01|ReloadIcon', 'undo', 'arrow-counter-clockwise'],
  RotateCw: ['RotateRight01|Reload', 'reload', 'arrow-clockwise'],
  Save: ['FloppyDisk', 'save', 'floppy-disk'],
  Search: ['Search01', 'search', 'magnifying-glass'],
  SearchX: ['SearchRemove', 'search', 'magnifying-glass-minus'],
  Server: ['ServerStack01', 'server', 'hard-drives'],
  Settings: ['Settings01', 'settings-cog', 'gear-six'],
  Shapes: ['GeometricShapes01', 'shapes', 'shapes'],
  Shield: ['Shield01|SecurityIcon|Security', 'shield', 'shield'],
  ShieldCheck: ['SecurityCheck', 'shield', 'shield-check'],
  SlidersHorizontal: ['FilterHorizontal|PreferenceHorizontal', 'sliders', 'sliders-horizontal'],
  Sparkles: ['SparklesIcon|Sparkles|MagicWand01', 'sparkles', 'sparkle'],
  Square: ['Stop|Square|SquareIcon', 'square', 'stop'],
  Star: ['Star|StarIcon', 'star', 'star'],
  Sun: ['Sun03|Sun01', 'sun', 'sun'],
  Tag: ['Tag01', 'tag|label|bookmark', 'tag'],
  Terminal: ['ComputerTerminal01|Terminal', 'terminal', 'terminal'],
  Trash2: ['Delete02', 'trash', 'trash'],
  Unlock: ['SquareUnlock02|SquareUnlock01', 'unlock', 'lock-simple-open'],
  Upload: ['Upload04|Upload01', 'upload', 'upload-simple'],
  User: ['User|UserIcon', 'user', 'user'],
  UserMinus: ['UserMinus01', 'user-minus', 'user-minus'],
  UserPlus: ['UserAdd01', 'user-plus', 'user-plus'],
  Users: ['UserMultiple|UserMultiple02', 'users', 'users'],
  UsersRound: ['UserGroup', 'users', 'users-three'],
  Wallpaper: ['ImageComposition|Image02', 'image', 'image-square'],
  WrapText: ['TextWrap', 'text-wrap|corner-down-left', 'arrow-u-down-left'],
  X: ['Cancel01', 'close', 'x'],
  Zap: ['Zap|FlashIcon|Flash', 'zap', 'lightning'],
};

const kebab = (s) => s.replace(/([a-z0-9])([A-Z])/g, '$1-$2').replace(/([a-z])([0-9])/g, '$1-$2').toLowerCase();
const attr = (s) => s.replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`);

const huge = createRequire(path.join(from, 'x.js'))('@hugeicons/core-free-icons');
function hugeicon(name) {
  const node = huge[name.endsWith('Icon') ? name : `${name}Icon`];
  return (
    node && [
      '0 0 24 24',
      // Stroke and joins sit on the <svg>, so the studio's line width applies.
      node.map(([tag, a]) => `<${tag}${Object.entries(a).filter(([k, v]) => !/^(key|strokeWidth|strokeLinecap|strokeLinejoin)$/.test(k) && !(k === 'stroke' && v === 'currentColor')).map(([k, v]) => ` ${attr(k)}="${v}"`).join('')}/>`).join(''),
    ]
  );
}
function svgFile(file) {
  if (!fs.existsSync(file)) return undefined;
  const s = fs.readFileSync(file, 'utf8');
  return [s.match(/viewBox="([^"]+)"/)[1], s.slice(s.indexOf('>') + 1, s.lastIndexOf('</svg>')).replace(/>\s+</g, '><').trim()];
}
const phosphor = (weight) => (n) => svgFile(path.join(from, '@phosphor-icons/core/assets', weight, `${n}-${weight}.svg`));

const PACKS = {
  hugeicons: [0, hugeicon],
  pixel: [1, (n) => svgFile(path.join(from, 'pixelarticons/svg', `${n}.svg`))],
  duotone: [2, phosphor('duotone')],
  solid: [2, phosphor('fill')],
  thin: [2, phosphor('light')],
};
for (const [pack, [col, read]] of Object.entries(PACKS)) {
  const icons = {};
  const missing = [];
  for (const [name, cols] of Object.entries(MAP)) {
    const hit = cols[col].split('|').map(read).find(Boolean);
    if (!hit) missing.push(name);
    else if (/<script|on\w+=|href=/i.test(hit[1])) throw new Error(`${pack}/${name}: unexpected markup`);
    else icons[kebab(name)] = hit;
  }
  fs.writeFileSync(path.join(out, `${pack}.json`), JSON.stringify(icons));
  console.log(pack, Object.keys(icons).length, 'missing:', missing.join(' ') || '-');
}
