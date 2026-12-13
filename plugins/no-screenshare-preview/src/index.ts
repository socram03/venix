const removeRequestHook = phoenix.discord.onRequest(
  { method: "POST", pathPrefix: "/streams/", pathSuffix: "/preview" },
  () => ({ response: { status: 204, body: "" } }),
);

phoenix.onUnload(() => {
  removeRequestHook();
});
