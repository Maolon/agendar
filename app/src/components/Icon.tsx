import {
  AlertTriangle,
  Archive,
  ArchiveRestore,
  ArrowRight,
  ArrowUpRight,
  BadgeCheck,
  Bot,
  Box,
  Check,
  ChevronLeft,
  ChevronRight,
  Circle,
  CircleDashed,
  CircleDot,
  Clock,
  Cloud,
  Columns2,
  CornerDownLeft,
  CornerUpRight,
  Drama,
  Eye,
  EyeOff,
  FileText,
  FolderOpen,
  FileVideo,
  Flag,
  Gauge,
  GitBranch,
  Hand,
  HelpCircle,
  Hourglass,
  Inbox,
  Library,
  Link,
  Lock,
  Mail,
  Maximize2,
  MessageSquare,
  Minimize2,
  Package,
  Paperclip,
  PauseCircle,
  Pencil,
  PenTool,
  Plus,
  Radar,
  Radio,
  Redo2,
  RefreshCw,
  Scan,
  Search,
  Send,
  Server,
  Settings,
  Shield,
  SmilePlus,
  Square,
  SquareDashed,
  Star,
  Tag,
  Target,
  Terminal,
  Timer,
  Trash2,
  Type,
  Undo2,
  User,
  X,
  ZoomIn,
  ZoomOut,
} from "lucide-react";

const ICONS = {
  "git-branch": GitBranch,
  package: Package,
  "circle-dashed": CircleDashed,
  "alert-triangle": AlertTriangle,
  eye: Eye,
  "message-square": MessageSquare,
  "help-circle": HelpCircle,
  "undo-2": Undo2,
  hourglass: Hourglass,
  lock: Lock,
  clock: Clock,
  timer: Timer,
  gauge: Gauge,
  shield: Shield,
  bot: Bot,
  user: User,
  check: Check,
  x: X,
  flag: Flag,
  "badge-check": BadgeCheck,
  drama: Drama,
  "arrow-right": ArrowRight,
  "refresh-cw": RefreshCw,
  "pause-circle": PauseCircle,
  pencil: Pencil,
  archive: Archive,
  "archive-restore": ArchiveRestore,
  "eye-off": EyeOff,
  "file-text": FileText,
  "folder-open": FolderOpen,
  "file-video": FileVideo,
  search: Search,
  "chevron-left": ChevronLeft,
  "chevron-right": ChevronRight,
  "corner-down-left": CornerDownLeft,
  "corner-up-right": CornerUpRight,
  inbox: Inbox,
  tag: Tag,
  target: Target,
  star: Star,
  link: Link,
  radar: Radar,
  radio: Radio,
  server: Server,
  settings: Settings,
  cloud: Cloud,
  terminal: Terminal,
  hand: Hand,
  "columns-2": Columns2,
  box: Box,
  "circle-dot": CircleDot,
  library: Library,
  "square-dashed": SquareDashed,
  "zoom-in": ZoomIn,
  "zoom-out": ZoomOut,
  scan: Scan,
  "redo-2": Redo2,
  mail: Mail,
  "pen-tool": PenTool,
  circle: Circle,
  "arrow-up-right": ArrowUpRight,
  square: Square,
  type: Type,
  paperclip: Paperclip,
  send: Send,
  "smile-plus": SmilePlus,
  "trash-2": Trash2,
  "maximize-2": Maximize2,
  "minimize-2": Minimize2,
  plus: Plus,
} as const;

export type IconName = keyof typeof ICONS;

export const ICON_NAMES = Object.keys(ICONS) as IconName[];

export const PROJECT_GLYPHS = [
  "radar",
  "radio",
  "box",
  "columns-2",
  "circle-dot",
  "library",
  "file-text",
  "server",
  "cloud",
  "terminal",
] as const;

export function isProjectGlyph(value: string | undefined): value is IconName {
  return !!value && (PROJECT_GLYPHS as readonly string[]).includes(value);
}

export function isIconName(value: string | undefined): value is IconName {
  return !!value && Object.prototype.hasOwnProperty.call(ICONS, value);
}

interface IconProps {
  name: IconName;
  className?: string;
  size?: number;
  strokeWidth?: number;
}

export function Icon({ name, className, size = 17, strokeWidth = 1.9 }: IconProps) {
  const Glyph = ICONS[name];
  return (
    <Glyph
      className={className ? `ic ${className}` : "ic"}
      size={size}
      strokeWidth={strokeWidth}
      aria-hidden="true"
      focusable={false}
    />
  );
}
