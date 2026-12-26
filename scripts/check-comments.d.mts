export interface Comment {
  start: number;
  text: string;
}
export function commentsIn(file: string, source: string, parseSync: typeof import("vite").parseSync): Comment[];
export function withoutComments(source: string, comments: Comment[]): string;
