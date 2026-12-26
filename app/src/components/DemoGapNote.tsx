import type { ProjectState } from "../api/types";
import { demoGap, demoGapHint, demoGapLine, demoGapWhat } from "../state/demoGap";
import { Icon } from "./Icon";

export function DemoGapNote({ project }: { project: ProjectState }) {
  const gap = demoGap(project);
  if (!gap?.over) return null;
  const what = demoGapWhat(gap);
  const line = demoGapLine(gap);
  const rest = line.startsWith(what) ? line.slice(what.length) : ` ${line}`;
  return (
    <p className="unblocks gapnote" role="note" title={demoGapHint(gap)}>
      <Icon name="eye-off" className="c2" />
      <span>
        {line.startsWith(what) ? <b>{what}</b> : null}
        {rest}
      </span>
    </p>
  );
}
