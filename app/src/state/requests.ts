import { newRequestId } from "../api/format";

export function retriedRequests() {
  let unsettled: { key: string; id: string } | null = null;
  return async <T extends object, R>(
    body: T,
    send: (request: T & { request_id: string }) => Promise<R>,
  ): Promise<R> => {
    const key = JSON.stringify(body);
    if (unsettled?.key !== key) unsettled = { key, id: newRequestId() };
    const attempt = unsettled;
    const result = await send({ request_id: attempt.id, ...body });
    if (unsettled === attempt) unsettled = null;
    return result;
  };
}
