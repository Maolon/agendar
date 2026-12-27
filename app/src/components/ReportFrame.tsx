import { mediaUrl } from "../state/delivery";

export function ReportFrame({ token, title, hidden }: { token: string; title: string; hidden?: boolean }) {
  return (
    <iframe
      className="report-frame"
      src={mediaUrl(token)}
      sandbox="allow-scripts"
      referrerPolicy="no-referrer"
      title={title}
      hidden={hidden}
    />
  );
}
